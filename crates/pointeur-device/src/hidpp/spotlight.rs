//! HID++ 2.0 operations for presenters (Logitech Spotlight).
//!
//! Features used (see docs/ARCHITECTURE.md §12):
//! - 0x0000 Root: ping (protocol version), feature lookup
//! - 0x0003 Firmware info: unit ID, model ID, firmware versions
//! - 0x0005 Device name
//! - 0x1000 Battery status (and its notifications)
//! - 0x1B04 Reprogrammable controls v4: divert controls, diverted-button notifications
//! - 0x1A00 Presenter control: vibration (spike 7)
//!
//! Plus, on a USB receiver, its HID++ 1.0 notification register (0x00) and the
//! device-connection notification (0x41).
//!
//! The receiver notification setup and the message details (feature lookup, battery,
//! firmware, diverting controls) are derived from the reverse engineering in
//! Projecteur's `src/device-hidpp.cc` and `src/hidpp.cc` (gbin/Projecteur@5a174f6;
//! Copyright 2018-2021 Jahn Fuchs, MIT license, see THIRD_PARTY_NOTICES.md).
//! Vibration, the long press and the firmware-version format come from Pointeur's own
//! spikes (7, 8), checked against what Solaar (GPL; no code taken) shows.

// SPDX-License-Identifier: Apache-2.0

use super::connection::{Connection, Error};
use super::message::{Message, RECEIVER_OR_DIRECT};

pub const FEATURE_ROOT: u16 = 0x0000;
pub const FEATURE_FIRMWARE: u16 = 0x0003;
pub const FEATURE_NAME: u16 = 0x0005;
pub const FEATURE_BATTERY: u16 = 0x1000;
pub const FEATURE_REPROG: u16 = 0x1B04;
pub const FEATURE_PRESENTER_CONTROL: u16 = 0x1A00;

/// The Spotlight's "Switch Highlight" control: the firmware's double-click of the top
/// button (spike 6).
pub const CID_SWITCH_HIGHLIGHT: u16 = 0x00DF;
/// "Cursor Button Long Press": holding the top button. Diverted, the cursor still moves
/// natively and HID++ reports the press and the release (spike 8).
pub const CID_LONG_PRESS: u16 = 0x00D8;

const GET_REGISTER: u8 = 0x81;
const SET_REGISTER: u8 = 0x80;
const REGISTER_NOTIFICATIONS: u8 = 0x00;
const NOTIFICATION_DEVICE_CONNECTION: u8 = 0x41;

/// Feature indexes on one device (0 = not supported).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    pub firmware: u8,
    pub name: u8,
    pub battery: u8,
    pub reprog: u8,
    pub presenter_control: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    /// HID++ protocol version, e.g. (4, 5).
    pub protocol: (u8, u8),
    pub unit_id: String,
    pub model_id: String,
    /// e.g. ["BOT 26.00.B0014", "MPO 01.00.B0028"]
    pub firmware: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Discharging,
    Charging,
    AlmostFull,
    Full,
    SlowCharging,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// Percent.
    pub level: u8,
    pub status: BatteryStatus,
}

/// Something the device told us without being asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Currently pressed diverted controls (empty: all released).
    DivertedButtons(Vec<u16>),
    Battery(Battery),
    /// The receiver reports the presenter (re)connected or went away (asleep, off).
    Link {
        connected: bool,
    },
    /// Motion of a control diverted with raw XY (the long press, while held): the
    /// Spotlight doesn't move the cursor itself then (spike 10a: ~100 per second,
    /// steps clipped to ±127).
    RawMotion {
        dx: i16,
        dy: i16,
    },
}

/// A presenter reachable over HID++ at `device_index` (1..6 behind a USB receiver,
/// 0xFF when connected directly over Bluetooth).
pub struct Presenter {
    pub conn: Connection,
    pub device_index: u8,
    pub features: Features,
}

impl Presenter {
    /// Pings the device and looks up the features Pointeur uses.
    pub async fn open(conn: Connection, device_index: u8) -> Result<(Self, (u8, u8)), Error> {
        let protocol = ping(&conn, device_index).await?;
        let lookup = |id| feature_index(&conn, device_index, id);
        let features = Features {
            firmware: lookup(FEATURE_FIRMWARE).await?,
            name: lookup(FEATURE_NAME).await?,
            battery: lookup(FEATURE_BATTERY).await?,
            reprog: lookup(FEATURE_REPROG).await?,
            presenter_control: lookup(FEATURE_PRESENTER_CONTROL).await?,
        };
        Ok((
            Self {
                conn,
                device_index,
                features,
            },
            protocol,
        ))
    }

    async fn call(&self, feature: u8, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        let answer = self
            .conn
            .request(Message::feature(
                self.device_index,
                feature,
                function,
                params,
            ))
            .await?;
        Ok(answer.params)
    }

    pub async fn name(&self) -> Result<String, Error> {
        if self.features.name == 0 {
            return Ok(String::new());
        }
        let len = usize::from(self.call(self.features.name, 0, &[]).await?[0]);
        let mut name = Vec::with_capacity(len);
        while name.len() < len {
            let chunk = self
                .call(self.features.name, 1, &[name.len() as u8])
                .await?;
            let take = (len - name.len()).min(chunk.len());
            if take == 0 {
                break;
            }
            name.extend_from_slice(&chunk[..take]);
        }
        Ok(String::from_utf8_lossy(&name)
            .trim_end_matches('\0')
            .to_owned())
    }

    /// Unit ID, model ID and firmware versions.
    pub async fn firmware(&self) -> Result<(String, String, Vec<String>), Error> {
        if self.features.firmware == 0 {
            return Ok(Default::default());
        }
        let info = self.call(self.features.firmware, 0, &[]).await?;
        let (count, unit_id, model_id) = parse_device_info(&info);
        let mut firmware = Vec::new();
        for entity in 0..count {
            let fw = self.call(self.features.firmware, 1, &[entity]).await?;
            if let Some(text) = format_firmware(&fw) {
                firmware.push(text);
            }
        }
        Ok((unit_id, model_id, firmware))
    }

    pub async fn battery(&self) -> Result<Option<Battery>, Error> {
        if self.features.battery == 0 {
            return Ok(None);
        }
        let p = self.call(self.features.battery, 0, &[]).await?;
        Ok(parse_battery(&p))
    }

    /// Diverts `cid` to software (or restores default reporting). Not persistent: the
    /// device forgets it when it reconnects.
    pub async fn set_diverted(&self, cid: u16, divert: bool) -> Result<(), Error> {
        if self.features.reprog == 0 {
            return Err(Error::Protocol(9)); // unsupported
        }
        // setCidReporting: cid, flags (bit0 divert, bit1 divert-valid).
        let [hi, lo] = cid.to_be_bytes();
        self.call(
            self.features.reprog,
            3,
            &[hi, lo, if divert { 0x03 } else { 0x02 }],
        )
        .await?;
        Ok(())
    }

    /// Whether `cid` is currently diverted (by anyone).
    pub async fn is_diverted(&self, cid: u16) -> Result<bool, Error> {
        if self.features.reprog == 0 {
            return Ok(false);
        }
        let [hi, lo] = cid.to_be_bytes();
        // getCidReporting: answer = cid, flags.
        let p = self.call(self.features.reprog, 2, &[hi, lo]).await?;
        Ok(p.get(2).is_some_and(|flags| flags & 0x01 != 0))
    }

    /// Diverts `cid` (or not) and, for controls that move the cursor, turns raw XY on or
    /// off: with it, the control's motion comes over HID++ (`Notice::RawMotion`) and the
    /// device doesn't move the cursor. setCidReporting flags: divert 0x01 (valid 0x02),
    /// raw XY 0x10 (valid 0x20).
    pub async fn set_reporting(&self, cid: u16, divert: bool, raw_xy: bool) -> Result<(), Error> {
        if self.features.reprog == 0 {
            return Err(Error::Protocol(9)); // unsupported
        }
        let [hi, lo] = cid.to_be_bytes();
        let flags = 0x02 | 0x20 | u8::from(divert) | if raw_xy { 0x10 } else { 0 };
        self.call(self.features.reprog, 3, &[hi, lo, flags]).await?;
        Ok(())
    }

    /// Whether `cid` is diverted, and with raw XY (by anyone).
    pub async fn reporting(&self, cid: u16) -> Result<(bool, bool), Error> {
        if self.features.reprog == 0 {
            return Ok((false, false));
        }
        let [hi, lo] = cid.to_be_bytes();
        // getCidReporting: answer = cid, flags (divert 0x01, raw XY 0x10).
        let p = self.call(self.features.reprog, 2, &[hi, lo]).await?;
        let flags = p.get(2).copied().unwrap_or(0);
        Ok((flags & 0x01 != 0, flags & 0x10 != 0))
    }

    /// Interprets a message from this device's connection, if it's about this device.
    pub fn notice(&self, m: &Message) -> Option<Notice> {
        parse_notice(m, self.device_index, &self.features)
    }
}

/// Presenter control (0x1A00), function 1: one buzz. `length` 0..=10 (0 ≈ 0.4 s,
/// spike 7), `intensity` 0..=255. Answered before the buzz ends; a command sent while
/// one plays has no noticeable effect. Parameters as Projecteur sends them (the 0xE8 is
/// unexplained).
pub async fn vibrate(
    conn: &Connection,
    device_index: u8,
    feature: u8,
    length: u8,
    intensity: u8,
) -> Result<(), Error> {
    conn.request(Message::feature(
        device_index,
        feature,
        1,
        &[length.min(10), 0xE8, intensity],
    ))
    .await
    .map(|_| ())
}

/// Root feature, function 1 (ping): returns the HID++ protocol version.
pub async fn ping(conn: &Connection, device_index: u8) -> Result<(u8, u8), Error> {
    const PING_DATA: u8 = 0x5A;
    let answer = conn
        .request(Message::feature(device_index, 0, 1, &[0, 0, PING_DATA]))
        .await?;
    Ok((answer.params[0], answer.params[1]))
}

/// Root feature, function 0 (getFeature): the index of `feature`, 0 if unsupported.
pub async fn feature_index(conn: &Connection, device_index: u8, feature: u16) -> Result<u8, Error> {
    if feature == FEATURE_ROOT {
        return Ok(0);
    }
    let [hi, lo] = feature.to_be_bytes();
    let answer = conn
        .request(Message::feature(device_index, 0, 0, &[hi, lo]))
        .await?;
    Ok(answer.params[0])
}

/// On a USB receiver: makes sure it reports device connections (wireless notifications
/// and "software present"), changing only those bits so other programs' settings stay.
pub async fn enable_receiver_notifications(conn: &Connection) -> Result<(), Error> {
    let current = conn
        .request(Message::register(
            RECEIVER_OR_DIRECT,
            GET_REGISTER,
            REGISTER_NOTIFICATIONS,
            &[],
        ))
        .await?;
    let flags = [current.params[0], current.params[1], current.params[2]];
    let wanted = with_connection_notifications(flags);
    if wanted != flags {
        conn.request(Message::register(
            RECEIVER_OR_DIRECT,
            SET_REGISTER,
            REGISTER_NOTIFICATIONS,
            &wanted,
        ))
        .await?;
    }
    Ok(())
}

/// Register 0x00 flags with "wireless notifications" (0x000100) and "software present"
/// (0x000800) set, everything else unchanged (Projecteur sets 0x000900).
pub fn with_connection_notifications(flags: [u8; 3]) -> [u8; 3] {
    [flags[0], flags[1] | 0x09, flags[2]]
}

pub fn parse_notice(m: &Message, device_index: u8, f: &Features) -> Option<Notice> {
    if m.device_index != device_index {
        return None;
    }
    // HID++ 1.0 device connection, from the receiver: params[0] bit 6 = link NOT established.
    if m.sub_id == NOTIFICATION_DEVICE_CONNECTION && device_index != RECEIVER_OR_DIRECT {
        return Some(Notice::Link {
            connected: m.params.first().is_some_and(|b| b & 0x40 == 0),
        });
    }
    // HID++ 2.0 notifications carry software ID 0.
    if m.software_id() != 0 || m.sub_id == 0 {
        return None;
    }
    if f.reprog != 0 && m.sub_id == f.reprog && m.function() == 0 {
        let cids = m
            .params
            .as_chunks::<2>()
            .0
            .iter()
            .take(4)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .filter(|&c| c != 0)
            .collect();
        return Some(Notice::DivertedButtons(cids));
    }
    if f.reprog != 0 && m.sub_id == f.reprog && m.function() == 1 && m.params.len() >= 4 {
        return Some(Notice::RawMotion {
            dx: i16::from_be_bytes([m.params[0], m.params[1]]),
            dy: i16::from_be_bytes([m.params[2], m.params[3]]),
        });
    }
    if f.battery != 0 && m.sub_id == f.battery && m.function() == 0 {
        return parse_battery(&m.params).map(Notice::Battery);
    }
    None
}

/// 0x1000 getBatteryLevelStatus / event: level %, next level %, status.
pub fn parse_battery(p: &[u8]) -> Option<Battery> {
    let (&level, &status) = (p.first()?, p.get(2)?);
    let status = match status {
        0 => BatteryStatus::Discharging,
        1 => BatteryStatus::Charging,
        2 => BatteryStatus::AlmostFull,
        3 => BatteryStatus::Full,
        4 => BatteryStatus::SlowCharging,
        _ => BatteryStatus::Error,
    };
    Some(Battery { level, status })
}

/// 0x0003 getDeviceInfo: entity count, unit ID (4 bytes), transport (2), model ID (6).
pub fn parse_device_info(p: &[u8]) -> (u8, String, String) {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    let count = p.first().copied().unwrap_or(0);
    let unit_id = p.get(1..5).map(hex).unwrap_or_default();
    let model_id = p.get(7..13).map(hex).unwrap_or_default();
    (count, unit_id, model_id)
}

/// 0x0003 getFwInfo: type, 3-letter prefix, number (BCD), revision (BCD), build (BCD,
/// 2 bytes). Formats as Solaar does, e.g. "BOT 26.00.B0014".
pub fn format_firmware(p: &[u8]) -> Option<String> {
    let prefix = std::str::from_utf8(p.get(1..4)?)
        .ok()?
        .trim_matches(char::from(0));
    let (number, revision) = (*p.get(4)?, *p.get(5)?);
    let build = u16::from_be_bytes([*p.get(6)?, *p.get(7)?]);
    // Entities without a name (e.g. a hardware revision) show blank in Solaar too.
    if prefix.is_empty() {
        return None;
    }
    Some(
        format!("{prefix} {number:02x}.{revision:02x}.B{build:04x}")
            .trim()
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(sub_id: u8, address: u8, params: &[u8]) -> Message {
        let mut p = params.to_vec();
        p.resize(16, 0);
        Message {
            long: true,
            device_index: 1,
            sub_id,
            address,
            params: p,
        }
    }

    const F: Features = Features {
        firmware: 2,
        name: 3,
        battery: 6,
        reprog: 7,
        presenter_control: 9,
    };

    #[test]
    fn parses_switch_highlight_press_and_release() {
        // Spike 6: feature index 7, function 0, software ID 0, CID 0x00DF.
        let press = note(7, 0x00, &[0x00, 0xDF]);
        assert_eq!(
            parse_notice(&press, 1, &F),
            Some(Notice::DivertedButtons(vec![CID_SWITCH_HIGHLIGHT]))
        );
        let release = note(7, 0x00, &[]);
        assert_eq!(
            parse_notice(&release, 1, &F),
            Some(Notice::DivertedButtons(vec![]))
        );
    }

    #[test]
    fn parses_raw_motion() {
        // Spike 10a: function 1 of 0x1B04, dx and dy as signed big-endian words.
        let m = note(7, 0x10, &[0xFF, 0xD3, 0x00, 0x09]);
        assert_eq!(
            parse_notice(&m, 1, &F),
            Some(Notice::RawMotion { dx: -45, dy: 9 })
        );
    }

    #[test]
    fn ignores_answers_to_other_programs() {
        // Same feature and function, but Solaar's software ID: not a notification.
        assert_eq!(parse_notice(&note(7, 0x02, &[0x00, 0xDF]), 1, &F), None);
        assert_eq!(
            parse_notice(&note(7, 0x00, &[0x00, 0xDF]), 2, &F),
            None,
            "other device"
        );
    }

    #[test]
    fn parses_battery_events() {
        let m = note(6, 0x00, &[80, 50, 0]);
        assert_eq!(
            parse_notice(&m, 1, &F),
            Some(Notice::Battery(Battery {
                level: 80,
                status: BatteryStatus::Discharging
            }))
        );
    }

    #[test]
    fn parses_receiver_connection_notices() {
        let mut m = note(0x41, 0x04, &[0x04]); // link established, kind 4 (presenter)
        m.long = false;
        assert_eq!(
            parse_notice(&m, 1, &F),
            Some(Notice::Link { connected: true })
        );
        m.params[0] = 0x44; // bit 6: link lost
        assert_eq!(
            parse_notice(&m, 1, &F),
            Some(Notice::Link { connected: false })
        );
    }

    #[test]
    fn keeps_other_programs_receiver_flags() {
        assert_eq!(with_connection_notifications([0, 0, 0]), [0, 0x09, 0]);
        assert_eq!(
            with_connection_notifications([0x10, 0x01, 0x02]),
            [0x10, 0x09, 0x02]
        );
    }

    #[test]
    fn formats_firmware_like_solaar() {
        // "1: BOT 26.00.B0014" from `solaar show` on the dev machine's Spotlight.
        let fw = [0x01, b'B', b'O', b'T', 0x26, 0x00, 0x00, 0x14];
        assert_eq!(format_firmware(&fw).as_deref(), Some("BOT 26.00.B0014"));
        assert_eq!(format_firmware(&[0; 8]), None);
        // Third entity on the dev machine's Spotlight: no name.
        assert_eq!(
            format_firmware(&[0x03, 0, 0, 0, 0x00, 0x00, 0x00, 0x5A]),
            None
        );
    }

    #[test]
    fn parses_unit_and_model_ids() {
        // Unit ID 4F90744F, model ID B503405C0000 (dev machine's Spotlight).
        let p = [
            0x03, 0x4F, 0x90, 0x74, 0x4F, 0x00, 0x00, 0xB5, 0x03, 0x40, 0x5C, 0x00, 0x00,
        ];
        let (count, unit, model) = parse_device_info(&p);
        assert_eq!(
            (count, unit.as_str(), model.as_str()),
            (3, "4F90744F", "B503405C0000")
        );
    }
}
