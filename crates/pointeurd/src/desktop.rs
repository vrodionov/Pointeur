//! Picks the desktop backend for the running session. GNOME is the only one so far;
//! KDE Plasma comes later (docs/ARCHITECTURE.md §15).

// SPDX-License-Identifier: Apache-2.0

use std::sync::Arc;

use tokio::sync::watch;
use tracing::info;

use crate::gnome;
use crate::notify::Notifier;

/// Starts the desktop checks for the current session, if there's a backend for it.
/// The receiver says whether the desktop side can move the cursor for Pointeur (its
/// extension runs and speaks this API version); false otherwise.
pub fn spawn(connection: zbus::Connection, notifier: Arc<Notifier>) -> watch::Receiver<bool> {
    let (moves_cursor, receiver) = watch::channel(false);
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.split(':').any(|d| d.eq_ignore_ascii_case("GNOME")) {
        tokio::spawn(gnome::run(connection, notifier, moves_cursor));
    } else {
        info!("no desktop backend for XDG_CURRENT_DESKTOP={desktop:?}; overlay unsupported here");
    }
    receiver
}
