//! HID++ support for presenters: device details, battery, the double-click
//! ("Switch Highlight") control and vibration. See docs/ARCHITECTURE.md §12.
//!
//! [`spawn_session`] runs one session per connected presenter. It finds nothing to do
//! for presenters without HID++ (they work as before, from their input devices only).

// SPDX-License-Identifier: Apache-2.0

pub mod connection;
pub mod message;
pub mod spotlight;

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;

use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::models::Model;
use connection::{Connection, Error};
use message::RECEIVER_OR_DIRECT;
use spotlight::{Battery, CID_LONG_PRESS, CID_SWITCH_HIGHLIGHT, DeviceInfo, Notice, Presenter};

/// Controls diverted to Pointeur: the double-click (it would reach the slideshow as two
/// clicks) and the long press (its press and release tell exactly when the presenter
/// points; native cursor motion continues). (control, name for the log)
const DIVERTED: [(u16, &str); 2] = [
    (CID_SWITCH_HIGHLIGHT, "Switch Highlight"),
    (CID_LONG_PRESS, "Long Press"),
];

/// After diverting, check it held at these delays: on a reconnect Solaar re-applies its
/// own saved setting about 2 s in (seen on the dev machine), and until we notice, a
/// double-click reaches the app as two clicks. Checking often keeps that gap short.
const VERIFY_SCHEDULE: [Duration; 8] = [
    Duration::from_millis(300),
    Duration::from_millis(700),
    Duration::from_millis(1200),
    Duration::from_millis(1800),
    Duration::from_millis(2400),
    Duration::from_millis(3000),
    Duration::from_millis(4000),
    Duration::from_millis(6000),
];
/// A presenter that is asleep at start is retried this often (and on any wake signal).
const RETRY_EVERY: Duration = Duration::from_secs(30);
/// Besides after each (re)connect and on wake, check the diversion this often: another
/// program (or a test copy of pointeurd) can reset it at any time.
const RECHECK_EVERY: Duration = Duration::from_secs(60);
/// A kept vibration that couldn't be delivered (presenter asleep) is played when the
/// presenter comes back within this time: late, it still says a mark has passed.
const VIBRATION_KEEP: Duration = Duration::from_secs(300);
/// Spike 7: pulses of length 0 (~0.4 s) are countable when they start 0.8 s apart.
const PULSE_LENGTH: u8 = 0;
const PULSE_EVERY: Duration = Duration::from_millis(800);
const LONG_LENGTH: u8 = 3;
/// Two long buzzes start this far apart: a long buzz plus a clear gap (to be tuned on
/// the device; spike 7 timed short pulses, not long buzzes).
const LONG_EVERY: Duration = Duration::from_millis(2500);
/// Spotlight's receiver: one paired device, always at index 1.
const RECEIVER_SLOT: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidppEvent {
    /// The presenter answered; its details.
    Ready(DeviceInfo),
    Battery(Battery),
    /// The firmware's double-click of the top button (only while diverted).
    SwitchHighlight,
    /// The presenter went to sleep or out of reach (the receiver lost the link).
    Unreachable,
    /// Motion of the presenter while its button is held, when raw motion is on (see
    /// [`HidppCommand::RawMotion`]): the presenter doesn't move the cursor then.
    Motion {
        dx: i16,
        dy: i16,
    },
    /// The top button held (pointing) or released (only while the long press is
    /// diverted). A release is also sent when the press state is lost (reconnect,
    /// diversion reset by another program).
    Hold(bool),
}

/// A vibration pattern (docs/ARCHITECTURE.md §12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// 1 to 3 short pulses.
    Pulses(u8),
    /// One long buzz.
    Long,
    /// The presentation's end: two long buzzes.
    End,
}

impl Pattern {
    /// From the settings' names: "1", "2", "3", "long", "end".
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "long" => Some(Self::Long),
            "end" => Some(Self::End),
            n => n
                .parse()
                .ok()
                .filter(|n| (1..=3).contains(n))
                .map(Self::Pulses),
        }
    }

    /// (length, delay before the next buzz) for each buzz.
    fn buzzes(self) -> Vec<(u8, Duration)> {
        match self {
            Self::Pulses(n) => (0..n).map(|_| (PULSE_LENGTH, PULSE_EVERY)).collect(),
            Self::Long => vec![(LONG_LENGTH, Duration::ZERO)],
            Self::End => vec![(LONG_LENGTH, LONG_EVERY), (LONG_LENGTH, Duration::ZERO)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidppCommand {
    /// Divert the double-click and the long press (see DIVERTED) to us, or give them
    /// back to the presenter.
    Divert(bool),
    /// Raw motion for the long press: the presenter stops moving the cursor while held,
    /// and its motion comes as [`HidppEvent::Motion`] (Pointeur moves the cursor). Off:
    /// the presenter moves the cursor itself.
    RawMotion(bool),
    /// The presenter is active (input seen): a good moment to retry if it was asleep,
    /// and to check the diversion.
    Wake,
    /// Play a vibration pattern at `intensity` (0..=255). If the presenter is
    /// unreachable (asleep) and `keep`, it plays when the presenter is back.
    Vibrate {
        pattern: Pattern,
        intensity: u8,
        keep: bool,
    },
}

#[derive(Clone)]
pub struct SessionHandle {
    commands: mpsc::Sender<HidppCommand>,
}

impl SessionHandle {
    pub fn send(&self, command: HidppCommand) {
        // Never block the caller; a full queue means the session is busy and will catch
        // up (the latest diversion wish is re-sent by the daemon on changes).
        let _ = self.commands.try_send(command);
    }
}

/// Finds the HID++ hidraw node and device index for a presenter, through sysfs.
/// USB receiver: the receiver's HID++ interface, device index 1. Bluetooth: the
/// device's own node, index 0xFF.
pub fn find_node(model: &Model) -> Option<(PathBuf, u8)> {
    let entries = fs::read_dir("/sys/class/hidraw").ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(uevent) = fs::read_to_string(dir.join("device/uevent")) else {
            continue;
        };
        let Some((bus, vendor, product)) = parse_hid_id(&uevent) else {
            continue;
        };
        if vendor != model.vendor || product != model.product {
            continue;
        }
        let Ok(descriptor) = fs::read(dir.join("device/report_descriptor")) else {
            continue;
        };
        if !is_hidpp_descriptor(&descriptor) {
            continue;
        }
        let index = if bus == 0x0005 {
            RECEIVER_OR_DIRECT
        } else {
            RECEIVER_SLOT
        };
        return Some((Path::new("/dev").join(entry.file_name()), index));
    }
    None
}

/// `HID_ID=0003:0000046D:0000C53E` → (bus, vendor, product).
fn parse_hid_id(uevent: &str) -> Option<(u16, u16, u16)> {
    let value = uevent.lines().find_map(|l| l.strip_prefix("HID_ID="))?;
    let mut parts = value.split(':').map(|p| u32::from_str_radix(p, 16).ok());
    let (bus, vendor, product) = (parts.next()??, parts.next()??, parts.next()??);
    Some((bus as u16, vendor as u16, product as u16))
}

/// HID++ interfaces have a vendor usage page (0xFF00, or 0xFF43 over Bluetooth) with
/// report IDs 0x10/0x11.
fn is_hidpp_descriptor(d: &[u8]) -> bool {
    let has = |pattern: &[u8]| d.windows(pattern.len()).any(|w| w == pattern);
    (has(&[0x06, 0x00, 0xFF]) || has(&[0x06, 0x43, 0xFF]))
        && (has(&[0x85, 0x10]) || has(&[0x85, 0x11]))
}

/// Starts a session for the presenter at `node`. Events arrive on `events`.
pub fn spawn_session(
    node: PathBuf,
    device_index: u8,
    divert: bool,
    events: mpsc::Sender<HidppEvent>,
) -> SessionHandle {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(run_session(node, device_index, divert, events, rx));
    SessionHandle { commands: tx }
}

struct Session {
    node: PathBuf,
    conn: Connection,
    device_index: u8,
    presenter: Option<Presenter>,
    divert: bool,
    /// Raw motion for the long press (see HidppCommand::RawMotion).
    raw_motion: bool,
    pressed: Vec<u16>,
    /// Controls this presenter can't divert (e.g. no long press on another model).
    undivertable: Vec<u16>,
    /// The long press is held, as last reported.
    held: bool,
    events: mpsc::Sender<HidppEvent>,
    /// When to check that the diversion still holds (see VERIFY_SCHEDULE).
    verify: VecDeque<tokio::time::Instant>,
    /// A vibration to play once the presenter is reachable again, and since when.
    pending_vibration: Option<(Pattern, u8, Instant)>,
}

async fn run_session(
    node: PathBuf,
    device_index: u8,
    divert: bool,
    events: mpsc::Sender<HidppEvent>,
    mut commands: mpsc::Receiver<HidppCommand>,
) {
    let Some((conn, mut notifications)) = open_with_retry(&node).await else {
        return;
    };
    if device_index != RECEIVER_OR_DIRECT
        && let Err(e) = spotlight::enable_receiver_notifications(&conn).await
    {
        debug!("{}: receiver notifications: {e}", node.display());
    }

    let mut s = Session {
        node,
        conn,
        device_index,
        presenter: None,
        divert,
        raw_motion: false,
        pressed: Vec::new(),
        undivertable: Vec::new(),
        held: false,
        events,
        verify: VecDeque::new(),
        pending_vibration: None,
    };
    s.init().await;
    let mut retry = tokio::time::interval(RETRY_EVERY);
    retry.tick().await; // the first tick is immediate
    let mut recheck = tokio::time::interval(RECHECK_EVERY);
    recheck.tick().await;

    loop {
        let verify = s.verify.front().copied();
        tokio::select! {
            m = notifications.recv() => match m {
                Some(m) => s.handle(&m).await,
                None => break, // node gone (unplugged)
            },
            c = commands.recv() => match c {
                Some(HidppCommand::Divert(on)) => {
                    s.divert = on;
                    s.apply_divert().await;
                }
                Some(HidppCommand::RawMotion(on)) => {
                    if on != s.raw_motion {
                        s.raw_motion = on;
                        s.apply_divert().await;
                    }
                }
                Some(HidppCommand::Wake) => {
                    if s.presenter.is_none() {
                        s.init().await;
                    } else {
                        s.verify_divert().await;
                    }
                }
                Some(HidppCommand::Vibrate { pattern, intensity, keep }) => {
                    s.vibrate(pattern, intensity, keep).await;
                }
                None => break, // daemon dropped the session
            },
            () = sleep_until(verify), if verify.is_some() => {
                s.verify.pop_front();
                s.verify_divert().await;
            }
            _ = retry.tick(), if s.presenter.is_none() => s.init().await,
            _ = recheck.tick(), if s.presenter.is_some() => s.verify_divert().await,
        }
    }
    debug!("{}: HID++ session ended", s.node.display());
}

/// udev grants access to a new node a moment after it appears (seen over Bluetooth:
/// "Permission denied" right at connect), so retry briefly before giving up.
async fn open_with_retry(node: &Path) -> Option<(Connection, mpsc::Receiver<message::Message>)> {
    const ATTEMPTS: u32 = 10;
    for attempt in 1..=ATTEMPTS {
        match Connection::open(node) {
            Ok(c) => return Some(c),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && attempt < ATTEMPTS => {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(e) => {
                warn!("{}: can't open for HID++: {e}", node.display());
                return None;
            }
        }
    }
    None
}

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl Session {
    async fn init(&mut self) {
        match self.try_init().await {
            Ok(()) => {}
            // Normal while the presenter sleeps or is connected another way (e.g. over
            // Bluetooth while its receiver is plugged in): the receiver answers with an
            // error or not at all. Retried on reconnect and every RETRY_EVERY.
            Err(Error::Timeout | Error::Protocol(_)) => {
                debug!(
                    "{}: presenter not reachable (asleep, or connected another way); will retry",
                    self.node.display()
                );
                self.presenter = None;
            }
            Err(e) => {
                warn!("{}: HID++ setup failed: {e}", self.node.display());
                self.presenter = None;
            }
        }
    }

    async fn try_init(&mut self) -> Result<(), Error> {
        let (p, protocol) = Presenter::open(self.conn.clone(), self.device_index).await?;
        self.undivertable.clear();
        let mut info = DeviceInfo {
            protocol,
            name: p.name().await?,
            ..Default::default()
        };
        (info.unit_id, info.model_id, info.firmware) = p.firmware().await?;
        let battery = p.battery().await?;
        info!(
            "HID++ {}.{}: {} (firmware {})",
            protocol.0,
            protocol.1,
            info.name,
            info.firmware.join(", ")
        );
        self.presenter = Some(p);
        self.emit(HidppEvent::Ready(info));
        if let Some(b) = battery {
            self.emit(HidppEvent::Battery(b));
        }
        self.apply_divert().await;
        if let Some((pattern, intensity, since)) = self.pending_vibration.take() {
            if since.elapsed() <= VIBRATION_KEEP {
                info!("presenter reachable again: playing the vibration it missed");
                self.vibrate(pattern, intensity, false).await;
            } else {
                info!("presenter reachable again; dropping a vibration it missed (too late)");
            }
        }
        Ok(())
    }

    /// Plays `pattern` in the background (pulses take a while; the session keeps
    /// handling messages). If the presenter can't be reached, keeps it for later.
    async fn vibrate(&mut self, pattern: Pattern, intensity: u8, keep: bool) {
        let Some(p) = &self.presenter else {
            self.missed(pattern, intensity, keep, "not set up yet");
            return;
        };
        let feature = p.features.presenter_control;
        if feature == 0 {
            debug!("{}: no vibration support", self.node.display());
            return;
        }
        let buzzes = pattern.buzzes();
        let first = buzzes[0].0;
        let (conn, index) = (self.conn.clone(), self.device_index);
        // The first buzz here, so an unreachable presenter is noticed now.
        match spotlight::vibrate(&conn, index, feature, first, intensity).await {
            Ok(()) => {
                debug!("vibrating: {pattern:?}");
                tokio::spawn(async move {
                    let mut delay = buzzes[0].1;
                    for &(length, next) in &buzzes[1..] {
                        tokio::time::sleep(delay).await;
                        if let Err(e) =
                            spotlight::vibrate(&conn, index, feature, length, intensity).await
                        {
                            warn!("vibration interrupted: {e}");
                            return;
                        }
                        delay = next;
                    }
                });
            }
            Err(e) => self.missed(pattern, intensity, keep, &e.to_string()),
        }
    }

    fn missed(&mut self, pattern: Pattern, intensity: u8, keep: bool, why: &str) {
        if keep {
            info!("presenter unreachable ({why}): vibration kept until it's back");
            self.pending_vibration = Some((pattern, intensity, Instant::now()));
        } else {
            info!("presenter unreachable ({why}): vibration dropped");
        }
    }

    async fn apply_divert(&mut self) {
        let Some(p) = &self.presenter else { return };
        let mut any = false;
        for (cid, name) in DIVERTED {
            if self.undivertable.contains(&cid) {
                continue;
            }
            // Raw motion only applies to the long press (the control that moves the
            // cursor), and only while diverted.
            let raw = cid == CID_LONG_PRESS && self.divert && self.raw_motion;
            let result = if cid == CID_LONG_PRESS {
                p.set_reporting(cid, self.divert, raw).await
            } else {
                p.set_diverted(cid, self.divert).await
            };
            match result {
                Ok(()) => {
                    debug!(
                        "{name} {}{}",
                        if self.divert { "diverted" } else { "default" },
                        if raw { ", raw motion" } else { "" }
                    );
                    any = true;
                }
                // Not every presenter has every control. Only trusted when an earlier
                // control just worked (an asleep presenter also answers with errors).
                Err(Error::Protocol(_)) if any => {
                    debug!("{name} ({cid:#06x}) can't be diverted on this presenter");
                    self.undivertable.push(cid);
                }
                Err(e) => warn!("can't set {name} reporting: {e}"),
            }
        }
        // Whatever was held before is unknown now: the next press is reported anew.
        self.set_held(false);
        let now = tokio::time::Instant::now();
        self.verify = if self.divert && any {
            VERIFY_SCHEDULE.iter().map(|d| now + *d).collect()
        } else {
            VecDeque::new()
        };
    }

    /// Another program (Solaar) may have reset a diversion: put it back.
    async fn verify_divert(&mut self) {
        let Some(p) = &self.presenter else { return };
        if !self.divert {
            return;
        }
        for (cid, name) in DIVERTED {
            if self.undivertable.contains(&cid) {
                continue;
            }
            let wanted_raw = cid == CID_LONG_PRESS && self.raw_motion;
            let reset = match p.reporting(cid).await {
                Ok((diverted, raw)) => !diverted || (cid == CID_LONG_PRESS && raw != wanted_raw),
                Err(_) => false,
            };
            if reset {
                info!("{name} diversion was reset by another program; re-applying");
                self.apply_divert().await;
                return;
            }
        }
    }

    fn set_held(&mut self, held: bool) {
        if held != self.held {
            self.held = held;
            self.emit(HidppEvent::Hold(held));
        }
    }

    async fn handle(&mut self, m: &message::Message) {
        let notice = match &self.presenter {
            Some(p) => p.notice(m),
            // Not set up yet: only the receiver's connection notice matters.
            None => spotlight::parse_notice(m, self.device_index, &Default::default()),
        };
        match notice {
            Some(Notice::Link { connected: true }) => {
                debug!("{}: presenter (re)connected", self.node.display());
                // Give the presenter (and other programs) a moment, then set up again:
                // the diversion doesn't survive a reconnect.
                tokio::time::sleep(Duration::from_millis(300)).await;
                self.init().await;
            }
            Some(Notice::Link { connected: false }) => {
                debug!("{}: presenter asleep or away", self.node.display());
                self.set_held(false);
                self.emit(HidppEvent::Unreachable);
            }
            Some(Notice::DivertedButtons(cids)) => {
                let newly = cids.contains(&CID_SWITCH_HIGHLIGHT)
                    && !self.pressed.contains(&CID_SWITCH_HIGHLIGHT);
                self.set_held(cids.contains(&CID_LONG_PRESS));
                self.pressed = cids;
                if newly {
                    self.emit(HidppEvent::SwitchHighlight);
                }
            }
            Some(Notice::Battery(b)) => self.emit(HidppEvent::Battery(b)),
            Some(Notice::RawMotion { dx, dy }) => self.emit(HidppEvent::Motion { dx, dy }),
            None => {}
        }
    }

    fn emit(&self, event: HidppEvent) {
        let motion = matches!(event, HidppEvent::Motion { .. });
        // A dropped motion step (~10 ms of movement) goes unnoticed; don't log each one.
        if self.events.try_send(event).is_err() && !motion {
            warn!("HID++ event dropped (daemon busy)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_patterns_and_spaces_pulses() {
        assert_eq!(Pattern::parse("2"), Some(Pattern::Pulses(2)));
        assert_eq!(Pattern::parse("long"), Some(Pattern::Long));
        assert_eq!(Pattern::parse("0"), None);
        assert_eq!(Pattern::parse("4"), None);
        assert_eq!(Pattern::Pulses(3).buzzes().len(), 3);
        assert!(
            Pattern::Pulses(2)
                .buzzes()
                .iter()
                .all(|&(l, d)| l == 0 && d >= Duration::from_millis(800))
        );
        assert_eq!(Pattern::Long.buzzes(), vec![(LONG_LENGTH, Duration::ZERO)]);
        assert_eq!(Pattern::parse("end"), Some(Pattern::End));
        let end = Pattern::End.buzzes();
        assert_eq!(end.len(), 2, "two long buzzes");
        assert!(end.iter().all(|&(l, _)| l == LONG_LENGTH));
        assert!(end[0].1 >= Duration::from_secs(2), "clearly apart");
    }

    #[test]
    fn parses_hid_ids() {
        let uevent = "DRIVER=logitech-djreceiver\nHID_ID=0003:0000046D:0000C53E\nHID_NAME=Logitech USB Receiver\n";
        assert_eq!(parse_hid_id(uevent), Some((0x0003, 0x046D, 0xC53E)));
        assert_eq!(parse_hid_id("HID_NAME=x\n"), None);
    }

    #[test]
    fn recognizes_hidpp_descriptors() {
        // Start of the dev machine's receiver HID++ interface (hidraw7).
        let hidpp = [
            0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x10, 0x75, 0x08,
        ];
        assert!(is_hidpp_descriptor(&hidpp));
        // The receiver's keyboard interface (hidraw5).
        let keyboard = [0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0];
        assert!(!is_hidpp_descriptor(&keyboard));
    }
}
