//! Slide keys (Next, Back) from a presenter's raw keyboard reports (hidraw).
//!
//! The presenter's keyboard input node can be grabbed by a key remapper (keyd with
//! `[ids] *` grabs every keyboard), and then its keys never reach Pointeur through
//! evdev. The hidraw node still gets every report and reading it takes nothing away
//! from anyone: the keys keep reaching the slideshow (through the remapper).
//!
//! Only used for "a key was pressed" (the presentation timer's trigger); the spot logic
//! keeps using evdev.

// SPDX-License-Identifier: Apache-2.0

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::mpsc;
use tracing::debug;

use crate::models::Model;
use crate::monitor::Press;

// HID keyboard usages.
const RIGHT: u8 = 0x4F;
const LEFT: u8 = 0x50;
const DOWN: u8 = 0x51;
const UP: u8 = 0x52;
const PAGE_DOWN: u8 = 0x4E;
const PAGE_UP: u8 = 0x4B;

/// Stops the reader when dropped (at its next report, or when the node goes away).
pub struct KeyReader {
    stop: Arc<AtomicBool>,
}

impl Drop for KeyReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts reading `model`'s keyboard reports, if it has a readable keyboard hidraw node.
pub fn spawn(model: &Model, presses: mpsc::Sender<Press>) -> Option<KeyReader> {
    let (node, report_id) = find_node(model)?;
    let file = match File::open(&node) {
        Ok(f) => f,
        Err(e) => {
            debug!("{}: can't read keyboard reports: {e}", node.display());
            return None;
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let spawned = std::thread::Builder::new()
        .name("keys".into())
        .spawn(move || read(file, &node, report_id, &presses, &flag));
    spawned.ok().map(|_| KeyReader { stop })
}

fn read(
    mut file: File,
    node: &Path,
    report_id: Option<u8>,
    out: &mpsc::Sender<Press>,
    stop: &AtomicBool,
) {
    debug!("{}: reading keyboard reports", node.display());
    let mut held: Vec<u8> = Vec::new();
    let mut buf = [0u8; 64];
    while !stop.load(Ordering::Relaxed) {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => break, // node gone
            Ok(n) => n,
        };
        let Some(keys) = keys_in(&buf[..n], report_id) else {
            continue;
        };
        for &usage in &keys {
            if !held.contains(&usage)
                && let Some(press) = press_of(usage)
                && out.blocking_send(press).is_err()
            {
                return;
            }
        }
        held = keys;
    }
    debug!("{}: keyboard reports ended", node.display());
}

fn press_of(usage: u8) -> Option<Press> {
    match usage {
        RIGHT | DOWN | PAGE_DOWN => Some(Press::Next),
        LEFT | UP | PAGE_UP => Some(Press::Back),
        _ => None,
    }
}

/// The pressed keys in a boot-layout keyboard report (modifiers, reserved, 6 keys),
/// after the report ID if the device uses one. `None` for other reports.
fn keys_in(report: &[u8], report_id: Option<u8>) -> Option<Vec<u8>> {
    let body = match report_id {
        Some(id) => report.strip_prefix(&[id])?,
        None => report,
    };
    let keys = body.get(2..8)?;
    Some(keys.iter().copied().filter(|&k| k > 1).collect())
}

/// The keyboard hidraw node for `model`, and its keyboard report ID (if any).
fn find_node(model: &Model) -> Option<(PathBuf, Option<u8>)> {
    for entry in fs::read_dir("/sys/class/hidraw").ok()?.flatten() {
        let dir = entry.path();
        let Ok(uevent) = fs::read_to_string(dir.join("device/uevent")) else {
            continue;
        };
        let id = format!("{:08X}:{:08X}", model.vendor, model.product);
        if !uevent
            .lines()
            .any(|l| l.starts_with("HID_ID=") && l.ends_with(&id))
        {
            continue;
        }
        let Ok(descriptor) = fs::read(dir.join("device/report_descriptor")) else {
            continue;
        };
        if let Some(report_id) = keyboard_report_id(&descriptor) {
            return Some((Path::new("/dev").join(entry.file_name()), report_id));
        }
    }
    None
}

/// If the descriptor has a keyboard application collection (Generic Desktop /
/// Keyboard): `Some(its report ID)`, `Some(None)` if the device uses no report IDs.
fn keyboard_report_id(d: &[u8]) -> Option<Option<u8>> {
    let (mut page, mut usage, mut depth) = (0u32, 0u32, 0usize);
    let mut in_keyboard = false;
    let mut i = 0;
    while i < d.len() {
        let prefix = d[i];
        if prefix == 0xFE {
            // Long item: size in the next byte.
            i += 3 + usize::from(*d.get(i + 1)?);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => usize::from(n),
        };
        let data = d.get(i + 1..i + 1 + size)?;
        let value = data
            .iter()
            .rev()
            .fold(0u32, |v, &b| (v << 8) | u32::from(b));
        match prefix & 0xFC {
            0x04 => page = value,  // Usage Page
            0x08 => usage = value, // Usage
            0xA0 => {
                // Collection
                if depth == 0 && page == 0x01 && usage == 0x06 {
                    in_keyboard = true;
                }
                depth += 1;
            }
            0xC0 => {
                // End Collection
                depth = depth.saturating_sub(1);
                if depth == 0 && in_keyboard {
                    return Some(None);
                }
            }
            0x84 if in_keyboard => return Some(Some(value as u8)), // Report ID
            0x84 if depth == 0 => {}
            _ => {}
        }
        i += 1 + size;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Spotlight receiver's (046d:c53e) keyboard interface, from the dev machine.
    const RECEIVER_KEYBOARD: &str = "05010906a101050719e029e71500250175019508810281039505050819012905910295017503910195067508150026a400050719002aa4008100c0";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn finds_the_receivers_keyboard_without_report_ids() {
        assert_eq!(keyboard_report_id(&hex(RECEIVER_KEYBOARD)), Some(None));
    }

    #[test]
    fn finds_a_keyboard_report_id_and_ignores_mice() {
        // Mouse collection (report 2), then keyboard collection (report 1).
        let d = hex("05010902a1018502c0" /* mouse */);
        assert_eq!(keyboard_report_id(&d), None);
        let d = hex("05010902a1018502c005010906a1018501050719e0c0");
        assert_eq!(keyboard_report_id(&d), Some(Some(1)));
    }

    #[test]
    fn reads_keys_from_reports() {
        assert_eq!(
            keys_in(&[0, 0, RIGHT, 0, 0, 0, 0, 0], None),
            Some(vec![RIGHT])
        );
        assert_eq!(
            keys_in(&[1, 0, 0, PAGE_UP, 0, 0, 0, 0, 0], Some(1)),
            Some(vec![PAGE_UP])
        );
        assert_eq!(
            keys_in(&[2, 0, 0, RIGHT, 0, 0, 0, 0, 0], Some(1)),
            None,
            "other report"
        );
        assert_eq!(
            keys_in(&[0, 0, 1, 1, 1, 1, 1, 1], None),
            Some(vec![]),
            "rollover error"
        );
        assert_eq!(press_of(RIGHT), Some(Press::Next));
        assert_eq!(press_of(LEFT), Some(Press::Back));
        assert_eq!(press_of(0x04), None, "A");
    }
}
