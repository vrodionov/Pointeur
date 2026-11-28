//! Supported presenters.
//!
//! Every entry here must also appear in `data/udev/70-pointeur.rules`, which grants
//! the logged-in user read access. Only add devices whose vendor:product pair belongs
//! to the presenter alone: generic USB chips (shared with keyboards or webcams) and
//! multi-device receivers such as Logi Bolt would expose other devices.
//!
//! The IDs (and which models leak motion after slide keys) are derived from the
//! reverse engineering in Projecteur's `devices.conf` (gbin/Projecteur@5a174f6;
//! Copyright 2018-2021 Jahn Fuchs, MIT license, see THIRD_PARTY_NOTICES.md).
//! Projecteur's other presenters are left out until each one's IDs are checked
//! against that rule.

// SPDX-License-Identifier: Apache-2.0

/// A supported presenter model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub vendor: u16,
    pub product: u16,
    /// Human-readable model name.
    pub name: &'static str,
    /// The device can leak a small movement when Next/Back is released; such motion
    /// right after a slide key must not turn the spot on.
    pub leaks_motion_after_slide_keys: bool,
}

pub const MODELS: &[Model] = &[
    Model {
        vendor: 0x046d,
        product: 0xc53e,
        name: "Logitech Spotlight (USB receiver)",
        leaks_motion_after_slide_keys: true,
    },
    Model {
        vendor: 0x046d,
        product: 0xb503,
        name: "Logitech Spotlight (Bluetooth)",
        leaks_motion_after_slide_keys: true,
    },
    Model {
        vendor: 0x046d,
        product: 0xb506,
        name: "Logitech Spotlight 2 (Bluetooth)",
        leaks_motion_after_slide_keys: true,
    },
];

/// Looks up a supported presenter by its input device IDs.
pub fn lookup(vendor: u16, product: u16) -> Option<&'static Model> {
    MODELS
        .iter()
        .find(|m| m.vendor == vendor && m.product == product)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_spotlight_receiver() {
        let model = lookup(0x046d, 0xc53e).expect("Spotlight receiver is supported");
        assert!(model.leaks_motion_after_slide_keys);
    }

    #[test]
    fn ignores_unknown_devices() {
        assert_eq!(lookup(0x046d, 0xc548), None, "Bolt receivers stay excluded");
        assert_eq!(lookup(0x0001, 0x0001), None);
    }

    #[test]
    fn udev_rule_covers_every_model() {
        let rules = include_str!("../../../data/udev/70-pointeur.rules");
        for m in MODELS {
            let line = format!(
                "ATTRS{{id/vendor}}==\"{:04x}\", ATTRS{{id/product}}==\"{:04x}\", TAG+=\"uaccess\"",
                m.vendor, m.product
            );
            assert!(
                rules.lines().any(|l| l.trim() == line),
                "70-pointeur.rules lacks an active line for {} ({line})",
                m.name
            );
            // HID++ (hidraw): USB by the receiver's USB IDs, Bluetooth by HID name.
            let hidraw = if m.name.contains("Bluetooth") {
                format!(
                    "KERNELS==\"0005:{:04X}:{:04X}.*\", TAG+=\"uaccess\"",
                    m.vendor, m.product
                )
            } else {
                format!(
                    "ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\", TAG+=\"uaccess\"",
                    m.vendor, m.product
                )
            };
            assert!(
                rules.lines().any(|l| l.trim() == hidraw),
                "70-pointeur.rules lacks a hidraw line for {} ({hidraw})",
                m.name
            );
        }
    }
}
