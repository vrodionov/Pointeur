//! Presenter support for Pointeur: which devices are presenters, how to find and read
//! them, and when the spotlight should be on.
//!
//! - [`models`]: the table of supported presenters.
//! - [`spot`]: the spotlight on/off state machine (pure logic, no I/O).
//! - [`hidpp`]: HID++ (Logitech): device details, battery, the double-click control.
//! - [`monitor`]: finds presenters (including hotplug), reads their input and drives
//!   the state machine, reporting [`monitor::Event`]s on a channel.
//! - [`keys`]: slide keys from the presenter's raw keyboard reports, which key
//!   remappers (keyd) can't take away.
//!
//! Only input devices whose IDs match [`models::MODELS`] are ever opened.

// SPDX-License-Identifier: Apache-2.0

pub mod hidpp;
pub mod keys;
pub mod models;
pub mod monitor;
pub mod spot;

pub use models::Model;
pub use monitor::{Event, MonitorHandle, PresenterInfo, Press, spawn};
pub use spot::{SpotChange, SpotConfig, SpotLogic};
