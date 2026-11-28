//! The settings pointeurd itself needs (GSettings `net.sevenportals.Pointeur`).
//!
//! GSettings change notifications need a GLib main loop, and pointeurd runs on tokio,
//! so a small thread runs one and forwards changes. Only the keys the daemon acts on
//! are watched; everything visual is read directly by the extension. The daemon
//! writes one key, `mode` (see [`set_mode`]).

// SPDX-License-Identifier: Apache-2.0

use gio::prelude::*;
use tokio::sync::mpsc;
use tracing::warn;

const SCHEMA: &str = "net.sevenportals.Pointeur";

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// `modes`: every pointing mode, in cycle order, with whether it's on.
    Modes(Vec<(String, bool)>),
    /// `mode`: the current pointing mode.
    Mode(String),
    /// `squarelight-selection`: "fixed" or "drag".
    SquarelightSelection(String),
    /// `pointer-motion`: Pointeur moves the cursor while pointing (true), or the
    /// presenter does ("native").
    PointerMotion(bool),
    /// `<mode>-speed`: the pointer's speed in a mode (1.0 standard).
    Speed(&'static str, f64),
    /// `timer-reminders`: (minutes, pattern).
    TimerReminders(Vec<(u32, String)>),
    /// `timer-duration`: minutes.
    TimerDuration(i32),
    /// `timer-end-signal`.
    TimerEndSignal(bool),
    /// `timer-trigger`: "either", "pointer" or "next".
    TimerTrigger(String),
    /// `timer-strength`: percent.
    TimerStrength(i32),
}

fn read(s: &gio::Settings, key: &str) -> Option<Change> {
    // GLib aborts on keys the installed schema lacks (an older schema next to a newer
    // daemon, e.g. mid-upgrade): skip those, the defaults apply.
    if !s
        .settings_schema()
        .is_some_and(|schema| schema.has_key(key))
    {
        return None;
    }
    Some(match key {
        "modes" => Change::Modes(s.value(key).get().unwrap_or_default()),
        "mode" => Change::Mode(s.string(key).into()),
        "squarelight-selection" => Change::SquarelightSelection(s.string(key).into()),
        "pointer-motion" => Change::PointerMotion(s.string(key) != "native"),
        "spotlight-speed" => Change::Speed("spotlight", s.double(key)),
        "magnifier-speed" => Change::Speed("magnifier", s.double(key)),
        "laser-speed" => Change::Speed("laser", s.double(key)),
        "squarelight-speed" => Change::Speed("squarelight", s.double(key)),
        "timer-reminders" => Change::TimerReminders(s.value(key).get().unwrap_or_default()),
        "timer-duration" => Change::TimerDuration(s.int(key)),
        "timer-end-signal" => Change::TimerEndSignal(s.boolean(key)),
        "timer-trigger" => Change::TimerTrigger(s.string(key).into()),
        "timer-strength" => Change::TimerStrength(s.int(key)),
        _ => return None,
    })
}

const KEYS: [&str; 13] = [
    "modes",
    "mode",
    "squarelight-selection",
    "pointer-motion",
    "spotlight-speed",
    "magnifier-speed",
    "laser-speed",
    "squarelight-speed",
    "timer-reminders",
    "timer-duration",
    "timer-end-signal",
    "timer-trigger",
    "timer-strength",
];

/// Sets `mode`. Blocking (it waits for dconf): call off the main loop. The change
/// comes back through [`watch`].
pub fn set_mode(mode: &str) {
    let installed = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(SCHEMA, true))
        .is_some_and(|schema| schema.has_key("mode"));
    if !installed {
        warn!("can't save the pointing mode: the settings schema lacks \"mode\"");
        return;
    }
    let settings = gio::Settings::new(SCHEMA);
    if let Err(e) = settings.set_string("mode", mode) {
        warn!("can't save the pointing mode: {e}");
    }
    gio::Settings::sync();
}

/// Starts watching. The current values arrive first, then each change.
pub fn watch() -> mpsc::UnboundedReceiver<Change> {
    let (tx, rx) = mpsc::unbounded_channel();
    let spawned = std::thread::Builder::new()
        .name("settings".into())
        .spawn(move || run(&tx));
    if let Err(e) = spawned {
        warn!("can't watch settings: {e}");
    }
    rx
}

fn run(tx: &mpsc::UnboundedSender<Change>) {
    let installed = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(SCHEMA, true))
        .is_some();
    if !installed {
        warn!("settings schema {SCHEMA} not installed: using defaults");
        return;
    }

    let context = glib::MainContext::new();
    let result = context.with_thread_default(|| {
        let settings = gio::Settings::new(SCHEMA);
        for key in KEYS {
            if let Some(change) = read(&settings, key) {
                let _ = tx.send(change);
            }
        }
        let tx = tx.clone();
        settings.connect_changed(None, move |s, key| {
            if let Some(change) = read(s, key) {
                let _ = tx.send(change);
            }
        });
        glib::MainLoop::new(Some(&context), false).run();
        drop(settings);
    });
    if let Err(e) = result {
        warn!("can't watch settings: {e}");
    }
}
