//! The tray icon (StatusNotifierItem, shown on GNOME by the AppIndicator extension).
//!
//! Menu: the connected presenter, the pointing modes that are on (pick one), Show Now,
//! the presentation timer, Preferences…, Quit. Menu actions are forwarded to the main
//! loop as [`TrayCommand`]s.
//!
//! If no tray host is running (stock Fedora without the AppIndicator extension), the
//! tray waits until one appears; Pointeur works without it.

// SPDX-License-Identifier: Apache-2.0

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem};
use ksni::{MenuItem, ToolTip, TrayMethods};
use tokio::sync::{Mutex, mpsc};
use tracing::{debug, info, warn};
use zbus::fdo::DBusProxy;

use crate::modes;
use pointeur_dbus::i18n::{fill, gettext};

const ICON_NAME: &str = "net.sevenportals.Pointeur-symbolic";
const FALLBACK_ICON: &str = "find-location-symbolic";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const PREFS_BINARY: &str = "pointeur-prefs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// The pointer (in the current mode), switched on by hand (or off).
    SetSpot(bool),
    /// Make this the current pointing mode.
    SelectMode(&'static str),
    /// Arm the presentation timer (also: restart at the next press).
    StartTimer,
    StopTimer,
    OpenPreferences,
    Quit,
}

/// What the tray shows; kept by [`TrayManager`] so a late-starting tray is up to date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    pub spot_active: bool,
    /// The pointing modes that are on, in order.
    pub modes: Vec<&'static str>,
    /// The current pointing mode.
    pub mode: &'static str,
    /// Squarelight draws its region (drag to select) rather than following the pointer.
    pub region_select: bool,
    /// Names of connected presenters.
    pub devices: Vec<String>,
    /// Battery of the first presenter, percent.
    pub battery: Option<u8>,
    pub timer: TrayTimer,
}

/// The presentation timer as the tray shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TrayTimer {
    /// Off: what arming would start ("30 min, 3 reminders").
    Off(String),
    #[default]
    Unknown,
    Armed,
    /// Running: "12:34 elapsed · 17:26 left".
    Running(String),
    /// Past the duration: "Overtime +2:15".
    Overtime(String),
}

struct PointeurTray {
    state: TrayState,
    icon_theme_path: String,
    icon_name: &'static str,
    prefs_available: bool,
    commands: mpsc::UnboundedSender<TrayCommand>,
}

impl PointeurTray {
    fn send(&self, command: TrayCommand) {
        let _ = self.commands.send(command);
    }

    fn device_line(&self) -> String {
        let names = match self.state.devices.as_slice() {
            [] => return gettext("No presenter connected"),
            [one] => one.clone(),
            // USB/Bluetooth handover: the same presenter can briefly appear twice.
            [first, ..] if self.state.devices.iter().all(|d| d == first) => first.clone(),
            many => many.join(", "),
        };
        match self.state.battery {
            Some(level) => fill(
                &gettext("{presenter} · {level} %"),
                &[("presenter", &names), ("level", &level.to_string())],
            ),
            None => names,
        }
    }
}

impl ksni::Tray for PointeurTray {
    fn id(&self) -> String {
        "pointeur".into()
    }

    fn title(&self) -> String {
        "Pointeur".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }

    fn icon_name(&self) -> String {
        self.icon_name.into()
    }

    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Pointeur".into(),
            description: self.device_line(),
            ..Default::default()
        }
    }

    // A click on the icon toggles the spotlight; the menu is on right-click.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCommand::SetSpot(!self.state.spot_active));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            StandardItem {
                label: self.device_line(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        menu.extend(self.pointer_items());
        menu.push(MenuItem::Separator);
        menu.extend(self.timer_items());
        menu.extend(self.other_items());
        menu
    }
}

impl PointeurTray {
    fn pointer_items(&self) -> Vec<MenuItem<Self>> {
        let mut items = Vec::new();
        // One mode on: nothing to choose.
        if self.state.modes.len() > 1 {
            let modes = self.state.modes.clone();
            items.push(
                RadioGroup {
                    selected: modes
                        .iter()
                        .position(|m| *m == self.state.mode)
                        .unwrap_or(0),
                    select: Box::new(move |tray: &mut Self, i| {
                        if let Some(&mode) = modes.get(i) {
                            tray.send(TrayCommand::SelectMode(mode));
                        }
                    }),
                    options: self
                        .state
                        .modes
                        .iter()
                        .map(|m| RadioItem {
                            label: modes::label(m),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into(),
            );
        }
        items.push(
            CheckmarkItem {
                label: self.show_label(),
                checked: self.state.spot_active,
                activate: Box::new(|tray: &mut Self| {
                    tray.send(TrayCommand::SetSpot(!tray.state.spot_active));
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }

    /// "Show Laser Now"; for Squarelight in drag to select, "Select Region" (with the
    /// mouse).
    fn show_label(&self) -> String {
        if self.state.mode == "squarelight" && self.state.region_select {
            gettext("Select Region")
        } else {
            fill(
                &gettext("Show {mode} Now"),
                &[("mode", &modes::label(self.state.mode))],
            )
        }
    }

    fn timer_items(&self) -> Vec<MenuItem<Self>> {
        let status = |label: &str| -> MenuItem<Self> {
            StandardItem {
                label: label.to_owned(),
                enabled: false,
                ..Default::default()
            }
            .into()
        };
        let action = |label: &str, enabled: bool, command: TrayCommand| -> MenuItem<Self> {
            StandardItem {
                label: label.to_owned(),
                enabled,
                activate: Box::new(move |tray: &mut Self| tray.send(command)),
                ..Default::default()
            }
            .into()
        };
        match &self.state.timer {
            TrayTimer::Unknown => vec![],
            TrayTimer::Off(summary) => vec![action(
                &fill(&gettext("Arm Timer ({summary})"), &[("summary", summary)]),
                true,
                TrayCommand::StartTimer,
            )],
            TrayTimer::Armed => vec![
                status(&gettext("Timer: starts at your first press")),
                action(&gettext("Cancel Timer"), true, TrayCommand::StopTimer),
            ],
            TrayTimer::Running(line) => vec![
                status(&fill(&gettext("Timer: {status}"), &[("status", line)])),
                action(
                    &gettext("Restart at Next Press"),
                    true,
                    TrayCommand::StartTimer,
                ),
                action(&gettext("Stop Timer"), true, TrayCommand::StopTimer),
            ],
            TrayTimer::Overtime(line) => vec![
                status(&fill(&gettext("Timer: {status}"), &[("status", line)])),
                action(&gettext("Stop Timer"), true, TrayCommand::StopTimer),
            ],
        }
    }

    fn other_items(&self) -> Vec<MenuItem<Self>> {
        vec![
            MenuItem::Separator,
            StandardItem {
                label: gettext("Preferences…"),
                enabled: self.prefs_available,
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::OpenPreferences)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: gettext("Quit Pointeur"),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Owns the tray (once it's running) and keeps it in sync with the daemon's state.
#[derive(Clone)]
pub struct TrayManager {
    state: Arc<Mutex<TrayState>>,
    handle: Arc<Mutex<Option<ksni::Handle<PointeurTray>>>>,
}

impl TrayManager {
    /// Starts the tray in the background; commands from its menu arrive on the
    /// returned receiver.
    pub fn spawn(connection: zbus::Connection) -> (Self, mpsc::UnboundedReceiver<TrayCommand>) {
        let (commands_tx, commands_rx) = mpsc::unbounded_channel();
        let manager = Self {
            state: Arc::new(Mutex::new(TrayState::default())),
            handle: Arc::new(Mutex::new(None)),
        };
        tokio::spawn(manager.clone().run(connection, commands_tx));
        (manager, commands_rx)
    }

    pub async fn update(&self, f: impl FnOnce(&mut TrayState)) {
        let mut state = self.state.lock().await;
        f(&mut state);
        let state = state.clone();
        if let Some(handle) = self.handle.lock().await.as_ref() {
            handle.update(|tray| tray.state = state).await;
        }
    }

    pub async fn shutdown(&self) {
        if let Some(handle) = self.handle.lock().await.take() {
            handle.shutdown().await;
        }
    }

    async fn run(self, connection: zbus::Connection, commands: mpsc::UnboundedSender<TrayCommand>) {
        let (icon_theme_path, icon_name) = find_icon();
        let prefs_available = find_prefs().is_some();
        let mut waiting_logged = false;

        loop {
            let tray = PointeurTray {
                state: self.state.lock().await.clone(),
                icon_theme_path: icon_theme_path.clone(),
                icon_name,
                prefs_available,
                commands: commands.clone(),
            };
            match tray.spawn().await {
                Ok(handle) => {
                    info!("tray icon shown");
                    // Catch up on changes made while spawning.
                    let state = self.state.lock().await.clone();
                    handle.update(|tray| tray.state = state).await;
                    *self.handle.lock().await = Some(handle);
                    return;
                }
                Err(ksni::Error::Watcher(_) | ksni::Error::WontShow) => {
                    if !waiting_logged {
                        info!(
                            "no tray host (on GNOME: the AppIndicator extension); \
                             the tray icon appears once one starts"
                        );
                        waiting_logged = true;
                    }
                    if !wait_for_watcher(&connection).await {
                        return;
                    }
                }
                Err(e) => {
                    warn!("tray icon unavailable: {e}");
                    return;
                }
            }
        }
    }
}

/// Waits until a StatusNotifierWatcher gets an owner. Returns false if that can't be
/// watched.
async fn wait_for_watcher(connection: &zbus::Connection) -> bool {
    let Ok(dbus) = DBusProxy::new(connection).await else {
        return false;
    };
    // Filtered by the bus: an unfiltered NameOwnerChanged stream can stall the
    // connection (see gnome.rs).
    let Ok(mut changes) = dbus
        .receive_name_owner_changed_with_args(&[(0, WATCHER_NAME)])
        .await
    else {
        return false;
    };
    while let Some(signal) = changes.next().await {
        if let Ok(args) = signal.args()
            && args.name.as_str() == WATCHER_NAME
            && args.new_owner.is_some()
        {
            debug!("tray host appeared");
            // Give the host a moment to be ready for registrations.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            return true;
        }
    }
    false
}

/// Where our icon is installed: (theme search path to pass to the host, icon name).
fn find_icon() -> (String, &'static str) {
    let relative = format!("hicolor/symbolic/apps/{ICON_NAME}.svg");
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let candidates = std::iter::once(data_home).chain(data_dirs.split(':').map(PathBuf::from));
    for dir in candidates {
        let icons = dir.join("icons");
        if icons.join(&relative).exists() {
            return (icons.display().to_string(), ICON_NAME);
        }
    }
    warn!("Pointeur's icon isn't installed; using {FALLBACK_ICON}");
    (String::new(), FALLBACK_ICON)
}

/// The preferences app: installed next to pointeurd (/usr/bin, ~/.local/bin), or on PATH.
fn find_prefs() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(PREFS_BINARY)))
        .filter(|p| is_executable(p))
        .or_else(|| find_in_path(PREFS_BINARY))
}

pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(binary))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

const PREFS_APP_ID: &str = "net.sevenportals.Pointeur.Preferences";
const PREFS_APP_PATH: &str = "/net/sevenportals/Pointeur/Preferences";

/// Opens the preferences window through D-Bus activation (`org.freedesktop.Application`),
/// the way GNOME's app grid does. The bus starts it as its own unit with the session's
/// environment: never as our child, so it isn't killed when this service stops and
/// leaves no zombie behind.
pub async fn open_preferences(connection: &zbus::Connection) {
    let platform_data: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
        std::collections::HashMap::new();
    if let Err(e) = connection
        .call_method(
            Some(PREFS_APP_ID),
            PREFS_APP_PATH,
            Some("org.freedesktop.Application"),
            "Activate",
            &(platform_data,),
        )
        .await
    {
        warn!("can't open the preferences ({PREFS_APP_ID}): {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tray(devices: &[&str]) -> PointeurTray {
        let (tx, _rx) = mpsc::unbounded_channel();
        PointeurTray {
            state: TrayState {
                devices: devices.iter().map(|d| (*d).to_owned()).collect(),
                ..Default::default()
            },
            icon_theme_path: String::new(),
            icon_name: ICON_NAME,
            prefs_available: false,
            commands: tx,
        }
    }

    #[test]
    fn device_line_reads_well() {
        assert_eq!(tray(&[]).device_line(), "No presenter connected");
        assert_eq!(tray(&["Spotlight"]).device_line(), "Spotlight");
        assert_eq!(
            tray(&["Spotlight", "Spotlight"]).device_line(),
            "Spotlight",
            "USB/Bluetooth handover shows one name"
        );
        assert_eq!(tray(&["A", "B"]).device_line(), "A, B");
        let mut t = tray(&["Spotlight"]);
        t.state.battery = Some(80);
        assert_eq!(t.device_line(), "Spotlight · 80 %");
    }

    #[test]
    fn modes_are_offered_only_when_there_is_a_choice() {
        let labels = |t: &PointeurTray| -> Vec<String> {
            t.pointer_items()
                .into_iter()
                .flat_map(|item| match item {
                    MenuItem::RadioGroup(g) => g.options.into_iter().map(|o| o.label).collect(),
                    MenuItem::Checkmark(c) => vec![c.label],
                    _ => vec![],
                })
                .collect()
        };
        let mut t = tray(&[]);
        t.state.modes = vec!["spotlight"];
        t.state.mode = "spotlight";
        assert_eq!(labels(&t), ["Show Spotlight Now"]);
        t.state.modes = vec!["magnifier", "spotlight"];
        t.state.mode = "magnifier";
        assert_eq!(labels(&t), ["Magnifier", "Spotlight", "Show Magnifier Now"]);
        t.state.modes = vec!["squarelight", "spotlight"];
        t.state.mode = "squarelight";
        t.state.region_select = true;
        assert_eq!(labels(&t), ["Squarelight", "Spotlight", "Select Region"]);
    }

    #[test]
    fn activating_toggles_the_spot() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut t = tray(&[]);
        t.commands = tx;
        ksni::Tray::activate(&mut t, 0, 0);
        assert_eq!(rx.try_recv(), Ok(TrayCommand::SetSpot(true)));
    }
}
