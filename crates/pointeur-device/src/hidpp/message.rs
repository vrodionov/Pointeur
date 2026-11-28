//! HID++ message framing.
//!
//! Layout (HID++ 1.0 registers and 2.0 features share it):
//!
//! | byte | short (0x10, 7 bytes) / long (0x11, 20 bytes)                    |
//! |------|------------------------------------------------------------------|
//! | 0    | report ID                                                        |
//! | 1    | device index (1..6 on a receiver, 0xFF for the receiver / Bluetooth) |
//! | 2    | 2.0: feature index; 1.0: sub ID (register command, notification) |
//! | 3    | 2.0: function << 4 | software ID; 1.0: register address          |
//! | 4..  | parameters                                                       |
//!
//! Software ID 0 marks a notification from the device; requests use a non-zero ID so
//! their answers can be told apart. Errors come back as feature index 0xFF (2.0) or
//! sub ID 0x8F (1.0).
//!
//! The framing is derived from Projecteur's `src/hidpp.{h,cc}` (gbin/Projecteur@5a174f6;
//! Copyright 2018-2021 Jahn Fuchs, MIT license, see THIRD_PARTY_NOTICES.md).

// SPDX-License-Identifier: Apache-2.0

pub const SHORT_REPORT: u8 = 0x10;
pub const LONG_REPORT: u8 = 0x11;
pub const SHORT_LEN: usize = 7;
pub const LONG_LEN: usize = 20;

/// The receiver itself, or a device connected directly (Bluetooth).
pub const RECEIVER_OR_DIRECT: u8 = 0xFF;
/// HID++ 2.0 error responses use this feature index.
pub const ERROR_20: u8 = 0xFF;
/// HID++ 1.0 error responses use this sub ID.
pub const ERROR_10: u8 = 0x8F;

/// Our software ID in requests. Answers are matched by it, so it must differ from every
/// other program talking HID++ to the same device at the same time. Known IDs (Solaar's
/// `logitech_receiver/base.py`): 0x07 OpenRGB, 0x0A LGSTrayEx, 0x0B Solaar, 0x0D Logitech
/// G HUB, 0x0F firmware. Sharing Solaar's 0x0B (as release 6 did) mixed Solaar's answers
/// into ours at login: wrong feature indexes, a garbled name, a wrong battery level.
pub const SOFTWARE_ID: u8 = 0x0E;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub long: bool,
    pub device_index: u8,
    /// Feature index (2.0) or sub ID (1.0).
    pub sub_id: u8,
    /// Function << 4 | software ID (2.0) or register address (1.0).
    pub address: u8,
    pub params: Vec<u8>,
}

impl Message {
    /// A HID++ 2.0 feature request (long report).
    pub fn feature(device_index: u8, feature_index: u8, function: u8, params: &[u8]) -> Self {
        Self {
            long: true,
            device_index,
            sub_id: feature_index,
            address: (function << 4) | SOFTWARE_ID,
            params: params.to_vec(),
        }
    }

    /// A HID++ 1.0 register request (short report).
    pub fn register(device_index: u8, sub_id: u8, register: u8, params: &[u8]) -> Self {
        Self {
            long: false,
            device_index,
            sub_id,
            address: register,
            params: params.to_vec(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let len = if self.long { LONG_LEN } else { SHORT_LEN };
        let mut bytes = vec![0u8; len];
        bytes[0] = if self.long { LONG_REPORT } else { SHORT_REPORT };
        bytes[1] = self.device_index;
        bytes[2] = self.sub_id;
        bytes[3] = self.address;
        let n = self.params.len().min(len - 4);
        bytes[4..4 + n].copy_from_slice(&self.params[..n]);
        bytes
    }

    /// Parses a report read from the HID++ hidraw node. Other reports (keyboard, mouse)
    /// can arrive on some interfaces; those return `None`.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (long, len) = match *bytes.first()? {
            SHORT_REPORT => (false, SHORT_LEN),
            LONG_REPORT => (true, LONG_LEN),
            _ => return None,
        };
        if bytes.len() < len {
            return None;
        }
        Some(Self {
            long,
            device_index: bytes[1],
            sub_id: bytes[2],
            address: bytes[3],
            params: bytes[4..len].to_vec(),
        })
    }

    /// For 2.0 messages: the function number.
    pub fn function(&self) -> u8 {
        self.address >> 4
    }

    /// For 2.0 messages: the software ID (0 for notifications).
    pub fn software_id(&self) -> u8 {
        self.address & 0x0F
    }

    /// Whether `self` answers `request` (same device, feature/sub ID and address).
    pub fn answers(&self, request: &Message) -> bool {
        self.device_index == request.device_index
            && self.sub_id == request.sub_id
            && self.address == request.address
    }

    /// If `self` is an error answer to `request`, the error code.
    pub fn error_for(&self, request: &Message) -> Option<u8> {
        if self.device_index != request.device_index || self.params.len() < 2 {
            return None;
        }
        let is_error = (self.sub_id == ERROR_20 || self.sub_id == ERROR_10)
            && self.address == request.sub_id
            && self.params[0] == request.address;
        is_error.then_some(self.params[1])
    }
}

/// HID++ 2.0 error codes.
pub fn error_name(code: u8) -> &'static str {
    match code {
        1 => "unknown",
        2 => "invalid argument",
        3 => "out of range",
        4 => "hardware error",
        5 => "Logitech internal",
        6 => "invalid feature index",
        7 => "invalid function",
        8 => "busy",
        9 => "unsupported",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_a_feature_request_like_the_probe() {
        // probe.py: setCidReporting(0x00DF, divert) on feature index 7, device 1.
        let m = Message::feature(1, 7, 3, &[0x00, 0xDF, 0x03]);
        let bytes = m.encode();
        assert_eq!(bytes.len(), LONG_LEN);
        assert_eq!(&bytes[..7], &[0x11, 0x01, 0x07, 0x3E, 0x00, 0xDF, 0x03]);
        assert!(bytes[7..].iter().all(|&b| b == 0));
    }

    #[test]
    fn encodes_a_register_request_like_projecteur() {
        // Projecteur: SetRegister 0x00 = {0x00, 0x09, 0x00} on the receiver.
        let m = Message::register(RECEIVER_OR_DIRECT, 0x80, 0x00, &[0x00, 0x09, 0x00]);
        assert_eq!(m.encode(), vec![0x10, 0xFF, 0x80, 0x00, 0x00, 0x09, 0x00]);
    }

    #[test]
    fn decodes_a_diverted_button_notification() {
        let mut bytes = vec![0x11, 0x01, 0x07, 0x00, 0x00, 0xDF];
        bytes.resize(LONG_LEN, 0);
        let m = Message::decode(&bytes).unwrap();
        assert_eq!(
            (m.device_index, m.sub_id, m.function(), m.software_id()),
            (1, 7, 0, 0)
        );
        assert_eq!(&m.params[..2], &[0x00, 0xDF]);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)] // guards a constant on purpose
    fn never_shares_a_software_id_with_known_tools() {
        for other in [0x07, 0x0A, 0x0B, 0x0D, 0x0F] {
            assert_ne!(SOFTWARE_ID, other);
        }
        assert!(
            SOFTWARE_ID & 0x08 != 0,
            "high bit set: never confused with notifications"
        );
    }

    #[test]
    fn ignores_other_reports() {
        assert_eq!(Message::decode(&[0x02, 0x00, 0x01]), None, "mouse report");
        assert_eq!(Message::decode(&[0x11, 0x01]), None, "truncated");
    }

    #[test]
    fn matches_answers_and_errors() {
        let req = Message::feature(1, 7, 3, &[0x00, 0xDF, 0x03]);
        let mut ok = req.clone();
        ok.params = vec![0x00, 0xDF, 0x03];
        assert!(ok.answers(&req));

        // 2.0 error: feature index 0xFF, address = request's feature index,
        // params[0] = request's address, params[1] = error code.
        let err = Message {
            long: true,
            device_index: 1,
            sub_id: ERROR_20,
            address: 7,
            params: vec![0x3E, 0x02],
        };
        assert!(!err.answers(&req));
        assert_eq!(err.error_for(&req), Some(2));
        assert_eq!(error_name(2), "invalid argument");
    }
}
