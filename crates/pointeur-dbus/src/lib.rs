//! The D-Bus interface between `pointeurd` and its clients (GNOME Shell extension,
//! preferences app). See `docs/ARCHITECTURE.md` §6.
//!
//! The daemon implements the interface; this crate holds the names and a client
//! proxy, so both sides agree on them.

// SPDX-License-Identifier: Apache-2.0

#[cfg(feature = "i18n")]
pub mod i18n;

#[cfg(feature = "proxy")]
use zbus::proxy;

/// Pointeur's version: the build's (`POINTEUR_VERSION`, set by the Makefile and the
/// packages, e.g. "1.0.0-0.3.git1a2b3c4" between releases), else the workspace version.
pub const VERSION: &str = match option_env!("POINTEUR_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// Well-known bus name owned by `pointeurd` on the session bus.
pub const BUS_NAME: &str = "net.sevenportals.Pointeur";
/// Object path of the daemon's main object.
pub const OBJECT_PATH: &str = "/net/sevenportals/Pointeur";
/// Interface name. The trailing number changes only on breaking changes.
pub const INTERFACE: &str = "net.sevenportals.Pointeur1";
/// Bumped on any incompatible change to the interface's behavior.
/// 2: `SpotState` replaced `SpotActive` and `SpotManual` (2026-11-27): two flags sent
/// one after the other could be briefly inconsistent ("on, not by hand" while a hand-
/// switched pointer was turned off read as a presenter hold).
/// 3: `Motion` (2026-11-27): the extension moves the cursor while pointing; pointeurd
/// only asks the presenter for raw motion when the extension speaks this version.
pub const API_VERSION: u32 = 3;

/// A connected presenter as published in the `Devices` property:
/// (model name, vendor ID, product ID).
pub type DeviceTuple = (String, u16, u16);

/// Client side of the daemon's interface.
#[cfg(feature = "proxy")]
#[proxy(
    interface = "net.sevenportals.Pointeur1",
    default_service = "net.sevenportals.Pointeur",
    default_path = "/net/sevenportals/Pointeur"
)]
pub trait Pointeur {
    /// Turns the spot on (stays on until turned off) or off.
    fn set_spot_active(&self, active: bool) -> zbus::Result<()>;

    /// Toggles the spot, as [`set_spot_active`](Self::set_spot_active) would.
    fn toggle_spot(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn api_version(&self) -> zbus::Result<u32>;

    /// pointeurd's version, e.g. "1.0.0".
    #[zbus(property)]
    fn version(&self) -> zbus::Result<String>;

    /// The pointer: "off", "pointing" (the presenter is pointing; ends on its own) or
    /// "manual" (switched on by hand: tray, preferences; the user is on a mouse).
    #[zbus(property)]
    fn spot_state(&self) -> zbus::Result<String>;

    /// Arms the presentation timer: it starts at the next press chosen by the
    /// `timer-trigger` setting and vibrates at the `timer-reminders` times.
    fn start_timer(&self) -> zbus::Result<()>;

    /// Stops (disarms) the presentation timer.
    fn stop_timer(&self) -> zbus::Result<()>;

    /// Plays a vibration pattern on the connected presenters: '1', '2', '3', 'long' or
    /// 'end'.
    fn test_vibration(&self, pattern: &str) -> zbus::Result<()>;

    /// A presenter was unplugged, changed connection, or went to sleep.
    #[zbus(signal)]
    fn presenter_lost(&self) -> zbus::Result<()>;

    /// The cursor's movement while pointing, in logical pixels (Pointeur moves it).
    #[zbus(signal)]
    fn motion(&self, dx: f64, dy: f64) -> zbus::Result<()>;

    /// A presenter button press: "top" (click), "next" or "back".
    #[zbus(signal)]
    fn press(&self, button: &str) -> zbus::Result<()>;

    /// "off", "armed" (waiting for the first press), "running" or "overtime" (past the
    /// presentation's duration, until stopped).
    #[zbus(property)]
    fn timer_state(&self) -> zbus::Result<String>;

    /// While running: when it started, in microseconds since the Unix epoch; else 0.
    #[zbus(property)]
    fn timer_started(&self) -> zbus::Result<u64>;

    /// Connected presenters. During a USB/Bluetooth handover the same presenter can
    /// appear twice for a few seconds.
    #[zbus(property)]
    fn devices(&self) -> zbus::Result<Vec<DeviceTuple>>;

    /// The first presenter's details: model, connection, device-name, firmware (as),
    /// unit-id, model-id, battery-level (u), battery-status. Keys are left out when
    /// unknown; empty when no presenter is connected.
    #[zbus(property)]
    fn details(
        &self,
    ) -> zbus::Result<std::collections::HashMap<String, zbus::zvariant::OwnedValue>>;
}
