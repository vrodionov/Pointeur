//! `pointeurd`: reads the presenter and publishes the spotlight state on the session
//! bus (`net.sevenportals.Pointeur`). Meant to run as a systemd user service; see
//! `docs/ARCHITECTURE.md` §4 and §12.
//!
//! Logging: `RUST_LOG` (default `info`). Under systemd, output goes to the journal.

// SPDX-License-Identifier: Apache-2.0

mod desktop;
mod gnome;
mod modes;
mod notify;
mod service;
mod settings;
mod timer;
mod tray;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use pointeur_dbus::{BUS_NAME, DeviceTuple, OBJECT_PATH};
use pointeur_device::hidpp::spotlight::{Battery, BatteryStatus, DeviceInfo};
use pointeur_device::hidpp::{self, HidppCommand, HidppEvent, Pattern, SessionHandle};
use pointeur_device::keys::{self, KeyReader};
use pointeur_device::{Event, MonitorHandle, PresenterInfo, Press, SpotChange, SpotConfig};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};
use zbus::fdo::RequestNameFlags;
use zbus::object_server::InterfaceRef;

use modes::Modes;
use notify::{Notice, Notifier};
use pointeur_dbus::i18n::{fill, gettext};
use service::{Details, Request, Service};
use settings::Change;
use timer::{Start, Timer, Trigger};
use tray::{TrayCommand, TrayManager, TrayTimer};

/// Below this (and discharging), warn once that the presenter's battery is low.
const LOW_BATTERY: u8 = 15;

#[tokio::main]
async fn main() -> ExitCode {
    init_logging();
    // The tray and notifications follow the session's language.
    pointeur_dbus::i18n::init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn init_logging() {
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    // Under systemd, stderr goes to the journal, which adds its own timestamps.
    let under_systemd = std::env::var_os("JOURNAL_STREAM").is_some();
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false);
    if under_systemd {
        builder.with_ansi(false).without_time().init();
    } else {
        builder.init();
    }
}

/// One connected presenter and what HID++ told us about it.
struct Presenter {
    info: PresenterInfo,
    hidpp: Option<SessionHandle>,
    /// Next/Back from the raw keyboard reports (see pointeur_device::keys).
    _keys: Option<KeyReader>,
    device: Option<DeviceInfo>,
    battery: Option<Battery>,
}

struct Daemon {
    iface: InterfaceRef<Service>,
    tray: TrayManager,
    notifier: Arc<Notifier>,
    monitor: MonitorHandle,
    connection: zbus::Connection,
    hidpp_events: mpsc::Sender<(String, HidppEvent)>,
    key_presses: mpsc::Sender<Press>,
    timer: Timer,
    /// `timer-strength`, as a vibration intensity (0..=255).
    strength: u8,
    /// In connection order; the first one is "the" presenter for details.
    presenters: Vec<Presenter>,
    /// Pointing modes (`modes`, `mode`); a double-click moves to the next.
    modes: Modes,
    /// Who moves the cursor while pointing (docs/ARCHITECTURE.md §4).
    motion: Motion,
}

/// Pointeur moves the cursor while the presenter points (instead of the presenter, with
/// GNOME's acceleration) when the setting asks for it and the extension can (it runs
/// and speaks this API). Then the presenter's raw motion comes over HID++, is scaled
/// here by the mode's speed, and goes to the extension (D-Bus signal `Motion`).
struct Motion {
    /// `pointer-motion` is "pointeur".
    wanted: bool,
    /// The extension can move the cursor.
    shell_ready: bool,
    /// `<mode>-speed`.
    speeds: std::collections::HashMap<&'static str, f64>,
}

impl Motion {
    fn active(&self) -> bool {
        self.wanted && self.shell_ready
    }
}

/// Cursor pixels per unit of the Spotlight's raw motion, at speed 1.0 (100 %). Spike
/// 10a: a brisk swing reports ~±800 units per 100 ms, slow pointing ~2-10 per report.
/// Tuned on the device: 0.5 felt sluggish, about twice that right.
const MOTION_GAIN: f64 = 1.0;

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (requests_tx, mut requests) = mpsc::channel(16);

    let connection = zbus::connection::Builder::session()?
        .serve_at(OBJECT_PATH, Service::new(requests_tx))?
        .build()
        .await?;
    // Exactly one daemon: no queueing, and neither replace nor allow being replaced
    // (zbus's default name request does both, so a second instance would silently
    // take over).
    connection
        .request_name_with_flags(BUS_NAME, RequestNameFlags::DoNotQueue.into())
        .await
        .map_err(|e| match e {
            zbus::Error::NameTaken => {
                format!("{BUS_NAME} is already owned: pointeurd is already running")
            }
            e => format!("can't own {BUS_NAME} on the session bus: {e}"),
        })?;
    let iface: InterfaceRef<Service> = connection.object_server().interface(OBJECT_PATH).await?;
    info!("pointeurd {}: serving {BUS_NAME}", pointeur_dbus::VERSION);

    let notifier = Arc::new(Notifier::new(connection.clone()));
    let mut shell_moves_cursor = desktop::spawn(connection.clone(), notifier.clone());
    let (tray, mut tray_commands) = TrayManager::spawn(connection.clone());
    let mut settings = settings::watch();
    let (monitor, mut events) = pointeur_device::spawn(SpotConfig::default())?;
    let (hidpp_tx, mut hidpp_events) = mpsc::channel(64);
    let (keys_tx, mut key_presses) = mpsc::channel(16);
    let mut clock = tokio::time::interval(Duration::from_secs(1));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut daemon = Daemon {
        iface,
        tray,
        notifier,
        monitor,
        connection,
        hidpp_events: hidpp_tx,
        key_presses: keys_tx,
        timer: Timer::default(),
        strength: 128,
        presenters: Vec::new(),
        modes: Modes::default(),
        motion: Motion {
            wanted: true,
            shell_ready: false,
            speeds: std::collections::HashMap::new(),
        },
    };

    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    loop {
        let due = daemon.timer.next_due();
        tokio::select! {
            Some(event) = events.recv() => daemon.on_presenter_event(event).await,
            Some(press) = key_presses.recv() => daemon.on_press(press).await,
            () = sleep_until(due), if due.is_some() => daemon.on_timer_due().await,
            _ = clock.tick(), if daemon.timer.is_running() => daemon.publish_timer().await,
            Some((key, event)) = hidpp_events.recv() => daemon.on_hidpp_event(&key, event).await,
            Some(change) = settings.recv() => daemon.on_setting(change).await,
            Ok(()) = shell_moves_cursor.changed() => {
                let ready = *shell_moves_cursor.borrow_and_update();
                daemon.set_motion(|m| m.shell_ready = ready);
            }
            Some(request) = requests.recv() => daemon.on_request(request).await,
            Some(command) = tray_commands.recv() => {
                if command == TrayCommand::Quit {
                    info!("quit from the tray menu");
                    break;
                }
                daemon.on_tray(command).await;
            }
            _ = sigterm.recv() => break,
            _ = sigint.recv() => break,
        }
    }
    info!("stopping");
    // Give the presenter back its default double-click (two ordinary clicks) and long
    // press.
    for p in &daemon.presenters {
        if let Some(h) = &p.hidpp {
            h.send(HidppCommand::Divert(false));
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    daemon.tray.shutdown().await;
    Ok(())
}

impl Daemon {
    async fn on_presenter_event(&mut self, event: Event) {
        match event {
            Event::Spot(change) => self.on_spot(change).await,
            Event::Connected(info) => {
                info!("presenter connected: {} ({})", info.model.name, info.key);
                let hidpp = self.start_hidpp(&info);
                let keys = keys::spawn(info.model, self.key_presses.clone());
                self.presenters.push(Presenter {
                    info,
                    hidpp,
                    _keys: keys,
                    device: None,
                    battery: None,
                });
                self.publish_devices().await;
            }
            Event::Disconnected(info) => {
                info!("presenter disconnected: {} ({})", info.model.name, info.key);
                // Dropping the session handle ends the HID++ session; a hold in progress
                // ends with it.
                self.presenters.retain(|p| p.info.key != info.key);
                self.monitor.set_held(false).await;
                self.presenter_lost().await;
                self.publish_devices().await;
            }
            Event::Unreadable { path, model } => {
                self.notifier
                    .once(Notice {
                        key: format!("unreadable:{}", path.display()),
                        summary: fill(
                            &gettext("Pointeur can't read your {presenter}"),
                            &[("presenter", model.name)],
                        ),
                        body: fill(
                            &gettext("No permission to read {device}. Reinstall Pointeur (or install its udev rule, 70-pointeur.rules), then reconnect the presenter."),
                            &[("device", &path.display().to_string())],
                        ),
                    })
                    .await;
            }
            Event::Press(press) => self.on_press(press).await,
        }
    }

    fn start_hidpp(&self, info: &PresenterInfo) -> Option<SessionHandle> {
        let Some((node, index)) = hidpp::find_node(info.model) else {
            debug!(
                "{}: no HID++ interface (or no access to it)",
                info.model.name
            );
            return None;
        };
        // Room for ~1 s of raw motion (100 reports per second) besides other events.
        let (tx, mut rx) = mpsc::channel(128);
        // Always divert the double-click, even with one mode on: otherwise it reaches
        // the slideshow as two clicks and advances two slides.
        let handle = hidpp::spawn_session(node, index, true, tx);
        if self.motion.active() {
            handle.send(HidppCommand::RawMotion(true));
        }
        // Tag the session's events with its presenter.
        let key = info.key.clone();
        let out = self.hidpp_events.clone();
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                if out.send((key.clone(), event)).await.is_err() {
                    break;
                }
            }
        });
        Some(handle)
    }

    async fn on_spot(&mut self, change: SpotChange) {
        let active = change.is_on();
        let state = match change {
            SpotChange::Off => "off",
            SpotChange::Pointing => "pointing",
            SpotChange::Manual => "manual",
        };
        if change == SpotChange::Pointing {
            // The presenter is awake: a good moment for HID++ to catch up if it slept.
            for p in &self.presenters {
                if let Some(h) = &p.hidpp {
                    h.send(HidppCommand::Wake);
                }
            }
            self.on_start(Start::Pointer).await;
        }
        self.tray.update(|t| t.spot_active = active).await;
        if self.iface.get_mut().await.update_spot(state) {
            let svc = self.iface.get().await;
            if let Err(e) = svc.spot_state_changed(self.iface.signal_emitter()).await {
                warn!("can't signal SpotState: {e}");
            }
        }
    }

    async fn on_hidpp_event(&mut self, key: &str, event: HidppEvent) {
        let Some(p) = self.presenters.iter_mut().find(|p| p.info.key == key) else {
            return;
        };
        match event {
            HidppEvent::Ready(device) => {
                p.device = Some(device);
                self.publish_details().await;
            }
            HidppEvent::Battery(b) => {
                p.battery = Some(b);
                let name = p.info.model.name;
                let low = b.level <= LOW_BATTERY && b.status == BatteryStatus::Discharging;
                if low {
                    self.notifier
                        .once(Notice {
                            key: format!("battery-low:{key}"),
                            summary: gettext("Presenter battery low"),
                            body: fill(
                                &gettext("{presenter} is at {level} %."),
                                &[("presenter", name), ("level", &b.level.to_string())],
                            ),
                        })
                        .await;
                }
                self.publish_details().await;
            }
            HidppEvent::Hold(held) => self.monitor.set_held(held).await,
            HidppEvent::Motion { dx, dy } => self.on_motion(dx, dy).await,
            HidppEvent::Unreachable => self.presenter_lost().await,
            HidppEvent::SwitchHighlight => {
                // Diverted even with one mode on; then it does nothing.
                if let Some(next) = self.modes.next() {
                    info!("double-click: {next}");
                    save_mode(next);
                }
            }
        }
    }

    async fn on_setting(&mut self, change: Change) {
        match change {
            Change::Modes(list) => {
                self.modes.set_list(&list);
                self.publish_modes().await;
            }
            Change::Mode(mode) => {
                self.modes.set_current(&mode);
                self.publish_modes().await;
            }
            Change::PointerMotion(wanted) => self.set_motion(|m| m.wanted = wanted),
            Change::Speed(mode, speed) => {
                self.motion.speeds.insert(mode, speed);
            }
            Change::SquarelightSelection(selection) => {
                let drag = selection == "drag";
                self.tray.update(|t| t.region_select = drag).await;
            }
            Change::TimerReminders(reminders) => {
                self.timer
                    .set_reminders(&reminders, tokio::time::Instant::now());
                self.publish_timer().await;
            }
            Change::TimerDuration(minutes) => {
                self.timer
                    .set_duration(minutes.max(1) as u32, tokio::time::Instant::now());
                self.publish_timer().await;
            }
            Change::TimerEndSignal(on) => {
                self.timer.set_end_signal(on, tokio::time::Instant::now());
                self.publish_timer().await;
            }
            Change::TimerTrigger(name) => self.timer.set_trigger(Trigger::parse(&name)),
            Change::TimerStrength(percent) => {
                self.strength = (percent.clamp(0, 100) * 255 / 100) as u8;
            }
        }
    }

    async fn on_press(&mut self, press: Press) {
        let name = match press {
            Press::Top => "top",
            Press::Next => "next",
            Press::Back => "back",
        };
        if let Err(e) = Service::press(self.iface.signal_emitter(), name).await {
            warn!("can't signal Press: {e}");
        }
        match press {
            Press::Top => self.on_start(Start::Pointer).await,
            Press::Next => self.on_start(Start::Next).await,
            Press::Back => {}
        }
    }

    async fn presenter_lost(&self) {
        if let Err(e) = Service::presenter_lost(self.iface.signal_emitter()).await {
            warn!("can't signal PresenterLost: {e}");
        }
    }

    /// Changes what decides who moves the cursor, and tells the presenters if the
    /// outcome changed.
    fn set_motion(&mut self, change: impl FnOnce(&mut Motion)) {
        let was = self.motion.active();
        change(&mut self.motion);
        let now = self.motion.active();
        if now != was {
            info!(
                "pointer motion: {}",
                if now {
                    "Pointeur moves the cursor"
                } else {
                    "native"
                }
            );
            for h in self.presenters.iter().filter_map(|p| p.hidpp.as_ref()) {
                h.send(HidppCommand::RawMotion(now));
            }
        }
    }

    /// The presenter moved while pointing (raw motion): scale it by the current mode's
    /// speed and let the extension move the cursor. It also counts as motion for the
    /// pointing state (the presenter doesn't move the cursor natively now).
    async fn on_motion(&mut self, dx: i16, dy: i16) {
        self.monitor.moved().await;
        if !self.motion.active() {
            return;
        }
        let speed = self
            .motion
            .speeds
            .get(self.modes.effective())
            .copied()
            .unwrap_or(1.0);
        let gain = MOTION_GAIN * speed;
        let (dx, dy) = (f64::from(dx) * gain, f64::from(dy) * gain);
        if let Err(e) = Service::motion(self.iface.signal_emitter(), dx, dy).await {
            debug!("can't signal Motion: {e}");
        }
    }

    async fn on_start(&mut self, start: Start) {
        if self
            .timer
            .press(start, tokio::time::Instant::now(), SystemTime::now())
        {
            info!("presentation timer started ({start:?})");
            self.publish_timer().await;
        }
    }

    async fn on_timer_due(&mut self) {
        if let Some(pattern) = self.timer.take_due(tokio::time::Instant::now()) {
            info!("presentation timer: vibrating ({pattern:?})");
            self.vibrate(pattern, true);
        }
        self.publish_timer().await;
    }

    /// `keep`: if a presenter is asleep, play it when it wakes (timer steps, not tests).
    fn vibrate(&self, pattern: Pattern, keep: bool) {
        let mut sent = false;
        for h in self.presenters.iter().filter_map(|p| p.hidpp.as_ref()) {
            h.send(HidppCommand::Vibrate {
                pattern,
                intensity: self.strength,
                keep,
            });
            sent = true;
        }
        if !sent {
            warn!("no presenter to vibrate ({pattern:?} missed)");
        }
    }

    async fn start_timer(&mut self) {
        self.timer.arm();
        info!("presentation timer armed ({})", self.timer.summary());
        self.publish_timer().await;
    }

    async fn stop_timer(&mut self) {
        if self.timer.state_name(tokio::time::Instant::now()) != "off" {
            info!("presentation timer stopped");
        }
        self.timer.stop();
        self.publish_timer().await;
    }

    async fn publish_timer(&self) {
        let now = tokio::time::Instant::now();
        let state = self.timer.state_name(now);
        let line = match state {
            "armed" => TrayTimer::Armed,
            "running" => TrayTimer::Running(self.timer.describe(now)),
            "overtime" => TrayTimer::Overtime(self.timer.describe(now)),
            _ => TrayTimer::Off(self.timer.summary()),
        };
        self.tray.update(|t| t.timer = line).await;
        let started = self.timer.started().map_or(0, |t| {
            t.duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_micros() as u64)
        });
        let (state_changed, started_changed) =
            self.iface.get_mut().await.update_timer(state, started);
        let svc = self.iface.get().await;
        let emitter = self.iface.signal_emitter();
        if state_changed && let Err(e) = svc.timer_state_changed(emitter).await {
            warn!("can't signal TimerState: {e}");
        }
        if started_changed && let Err(e) = svc.timer_started_changed(emitter).await {
            warn!("can't signal TimerStarted: {e}");
        }
    }

    async fn on_request(&mut self, request: Request) {
        match request {
            Request::SetSpot(on) => {
                info!(
                    "spot {} requested over D-Bus",
                    if on { "on" } else { "off" }
                );
                self.monitor.set_spot(on).await;
            }
            Request::StartTimer => self.start_timer().await,
            Request::StopTimer => self.stop_timer().await,
            Request::TestVibration(pattern) => {
                info!("test vibration ({pattern:?})");
                self.vibrate(pattern, false);
            }
        }
    }

    async fn on_tray(&mut self, command: TrayCommand) {
        match command {
            TrayCommand::SetSpot(on) => self.monitor.set_spot(on).await,
            TrayCommand::SelectMode(mode) => save_mode(mode),
            TrayCommand::OpenPreferences => {
                // Off the main loop: activation can take a moment to start the app.
                let connection = self.connection.clone();
                tokio::spawn(async move { tray::open_preferences(&connection).await });
            }
            TrayCommand::StartTimer => self.start_timer().await,
            TrayCommand::StopTimer => self.stop_timer().await,
            TrayCommand::Quit => {}
        }
    }

    /// Shows the modes in the tray, and keeps `mode` on a mode that is on (e.g. after
    /// the current one was switched off in the preferences).
    async fn publish_modes(&self) {
        if let Some(mode) = self.modes.correction() {
            info!("pointing mode is off; switching to {mode}");
            save_mode(mode);
        }
        let (on, mode) = (self.modes.on().to_vec(), self.modes.effective());
        self.tray
            .update(|t| {
                t.modes = on;
                t.mode = mode;
            })
            .await;
    }

    async fn publish_devices(&self) {
        let names: Vec<String> = self
            .presenters
            .iter()
            .map(|p| p.info.model.name.to_owned())
            .collect();
        self.tray.update(|t| t.devices = names).await;
        let devices: Vec<DeviceTuple> = self
            .presenters
            .iter()
            .map(|p| {
                (
                    p.info.model.name.to_owned(),
                    p.info.model.vendor,
                    p.info.model.product,
                )
            })
            .collect();
        if self.iface.get_mut().await.update_devices(devices) {
            let svc = self.iface.get().await;
            if let Err(e) = svc.devices_changed(self.iface.signal_emitter()).await {
                warn!("can't signal Devices: {e}");
            }
        }
        self.publish_details().await;
    }

    async fn publish_details(&self) {
        let details = self.presenters.first().map(details_of).unwrap_or_default();
        let battery = details.battery_level;
        self.tray.update(|t| t.battery = battery).await;
        if self.iface.get_mut().await.update_details(details) {
            let svc = self.iface.get().await;
            if let Err(e) = svc.details_changed(self.iface.signal_emitter()).await {
                warn!("can't signal Details: {e}");
            }
        }
    }
}

/// Saves the pointing mode; the extension and the tray follow the setting.
fn save_mode(mode: &'static str) {
    tokio::task::spawn_blocking(move || settings::set_mode(mode));
}

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn details_of(p: &Presenter) -> Details {
    let bluetooth = p.info.model.name.contains("Bluetooth");
    let mut d = Details {
        model: p.info.model.name.to_owned(),
        connection: if bluetooth {
            "Bluetooth"
        } else {
            "USB receiver"
        }
        .to_owned(),
        ..Default::default()
    };
    if let Some(dev) = &p.device {
        d.device_name = dev.name.clone();
        d.firmware = dev.firmware.clone();
        d.unit_id = dev.unit_id.clone();
        d.model_id = dev.model_id.clone();
    }
    if let Some(b) = p.battery {
        d.battery_level = Some(b.level);
        d.battery_status = battery_status_name(b.status).to_owned();
    }
    d
}

fn battery_status_name(status: BatteryStatus) -> &'static str {
    match status {
        BatteryStatus::Discharging => "discharging",
        BatteryStatus::Charging | BatteryStatus::SlowCharging => "charging",
        BatteryStatus::AlmostFull => "almost full",
        BatteryStatus::Full => "full",
        BatteryStatus::Error => "error",
    }
}
