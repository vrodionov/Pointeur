//! The daemon's D-Bus object (`net.sevenportals.Pointeur1`).
//!
//! The object only holds published state and forwards requests; it knows nothing
//! about devices, which keeps it testable over a private connection.

// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;

use pointeur_dbus::{API_VERSION, DeviceTuple};
use pointeur_device::hidpp::Pattern;
use tokio::sync::mpsc;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{fdo, interface};

/// A request from a D-Bus client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Switch the spot on (manual) or off.
    SetSpot(bool),
    /// Arm the presentation timer (also restarts a running one).
    StartTimer,
    StopTimer,
    TestVibration(Pattern),
}

/// Details of the (first) connected presenter, from HID++ where available.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    /// Pointeur's model name, e.g. "Logitech Spotlight (USB receiver)".
    pub model: String,
    /// "USB receiver" or "Bluetooth".
    pub connection: String,
    /// The name the device reports, e.g. "SPOTLIGHT".
    pub device_name: String,
    pub firmware: Vec<String>,
    pub unit_id: String,
    pub model_id: String,
    /// Percent, if known.
    pub battery_level: Option<u8>,
    /// "discharging", "charging", "full", …
    pub battery_status: String,
}

impl Details {
    fn to_dict(&self) -> HashMap<String, OwnedValue> {
        let mut d = HashMap::new();
        let mut put = |key: &str, value: Value<'_>| {
            if let Ok(v) = OwnedValue::try_from(value) {
                d.insert(key.to_owned(), v);
            }
        };
        if self.model.is_empty() {
            return HashMap::new();
        }
        put("model", Value::from(self.model.as_str()));
        put("connection", Value::from(self.connection.as_str()));
        if !self.device_name.is_empty() {
            put("device-name", Value::from(self.device_name.as_str()));
        }
        if !self.firmware.is_empty() {
            put("firmware", Value::from(self.firmware.clone()));
        }
        if !self.unit_id.is_empty() {
            put("unit-id", Value::from(self.unit_id.as_str()));
        }
        if !self.model_id.is_empty() {
            put("model-id", Value::from(self.model_id.as_str()));
        }
        if let Some(level) = self.battery_level {
            put("battery-level", Value::from(u32::from(level)));
            put("battery-status", Value::from(self.battery_status.as_str()));
        }
        d
    }
}

#[derive(Debug)]
pub struct Service {
    /// "off", "pointing" or "manual" (see the SpotState property).
    spot_state: &'static str,
    devices: Vec<DeviceTuple>,
    details: Details,
    timer_state: String,
    /// Microseconds since the epoch; 0 unless running.
    timer_started: u64,
    /// Why StartTimer would fail, if it would.
    requests: mpsc::Sender<Request>,
}

impl Service {
    pub fn new(requests: mpsc::Sender<Request>) -> Self {
        Self {
            spot_state: "off",
            devices: Vec::new(),
            details: Details::default(),
            timer_state: "off".into(),
            timer_started: 0,
            requests,
        }
    }

    /// Updates the published spot state ("off", "pointing", "manual"). Returns whether
    /// it changed, so the caller can emit `PropertiesChanged`.
    pub fn update_spot(&mut self, state: &'static str) -> bool {
        let changed = self.spot_state != state;
        self.spot_state = state;
        changed
    }

    /// Updates the published device list. Returns whether it changed.
    pub fn update_devices(&mut self, devices: Vec<DeviceTuple>) -> bool {
        let changed = self.devices != devices;
        self.devices = devices;
        changed
    }

    /// Updates the timer's published state. Returns which properties changed
    /// (`TimerState`, `TimerStarted`).
    pub fn update_timer(&mut self, state: &str, started: u64) -> (bool, bool) {
        let changed = (self.timer_state != state, self.timer_started != started);
        state.clone_into(&mut self.timer_state);
        self.timer_started = started;
        changed
    }

    pub fn update_details(&mut self, details: Details) -> bool {
        let changed = self.details != details;
        self.details = details;
        changed
    }
}

#[interface(name = "net.sevenportals.Pointeur1")]
impl Service {
    async fn set_spot_active(&self, active: bool) {
        let _ = self.requests.send(Request::SetSpot(active)).await;
    }

    async fn toggle_spot(&self) {
        let _ = self
            .requests
            .send(Request::SetSpot(self.spot_state == "off"))
            .await;
    }

    /// Arms the presentation timer: it starts at the first press chosen by
    /// `timer-trigger`, vibrates at the `timer-reminders` (and the end signal at
    /// `timer-duration`), then counts overtime. Restarts a running one.
    async fn start_timer(&self) -> fdo::Result<()> {
        let _ = self.requests.send(Request::StartTimer).await;
        Ok(())
    }

    async fn stop_timer(&self) {
        let _ = self.requests.send(Request::StopTimer).await;
    }

    /// Plays a pattern ("1", "2", "3", "long", "end") on the connected presenters.
    async fn test_vibration(&self, pattern: &str) -> fdo::Result<()> {
        let pattern = Pattern::parse(pattern)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown pattern {pattern:?}")))?;
        if self.devices.is_empty() {
            return Err(fdo::Error::Failed("No presenter is connected.".into()));
        }
        let _ = self.requests.send(Request::TestVibration(pattern)).await;
        Ok(())
    }

    /// A press of a presenter button: "top" (a click of the top button; holding it
    /// shows the pointer instead), "next" or "back". The extension uses it to dismiss
    /// a held Squarelight selection.
    #[zbus(signal)]
    pub async fn press(emitter: &SignalEmitter<'_>, button: &str) -> zbus::Result<()>;

    /// The cursor's movement while the presenter points, in logical pixels, when
    /// Pointeur moves the cursor (~100 per second; see docs/ARCHITECTURE.md §4).
    #[zbus(signal)]
    pub async fn motion(emitter: &SignalEmitter<'_>, dx: f64, dy: f64) -> zbus::Result<()>;

    /// A presenter was unplugged, changed connection, or went to sleep: anything that
    /// stays on screen between presses (a Squarelight selection) is cleared.
    #[zbus(signal)]
    pub async fn presenter_lost(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// "off", "armed" (waiting for the first press), "running" or "overtime" (past the
    /// duration; counting on until stopped).
    #[zbus(property)]
    fn timer_state(&self) -> String {
        self.timer_state.clone()
    }

    /// While running: when it started, in microseconds since the Unix epoch; else 0.
    #[zbus(property)]
    fn timer_started(&self) -> u64 {
        self.timer_started
    }

    #[zbus(property)]
    fn api_version(&self) -> u32 {
        API_VERSION
    }

    /// pointeurd's version, e.g. "1.0.0" (for bug reports).
    #[zbus(property)]
    fn version(&self) -> String {
        pointeur_dbus::VERSION.into()
    }

    /// "off", "pointing" (the presenter points; ends on its own) or "manual"
    /// (switched on by hand). One property, so it never changes in two steps.
    #[zbus(property)]
    fn spot_state(&self) -> String {
        self.spot_state.into()
    }

    #[zbus(property)]
    fn devices(&self) -> Vec<DeviceTuple> {
        self.devices.clone()
    }

    /// The first connected presenter's details (empty when none): model, connection,
    /// device-name, firmware, unit-id, model-id, battery-level, battery-status.
    #[zbus(property)]
    fn details(&self) -> HashMap<String, OwnedValue> {
        self.details.to_dict()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pointeur_dbus::{OBJECT_PATH, PointeurProxy};
    use zbus::connection::Builder;
    use zbus::{Connection, Guid};

    /// A server/client pair over a private socket: no bus daemon needed.
    async fn connect(service: Service) -> (Connection, Connection) {
        let (server_end, client_end) = tokio::net::UnixStream::pair().unwrap();
        let guid = Guid::generate();
        let server = Builder::unix_stream(server_end)
            .server(guid)
            .unwrap()
            .p2p()
            .serve_at(OBJECT_PATH, service)
            .unwrap()
            .build();
        let client = Builder::unix_stream(client_end).p2p().build();
        let (server, client) = tokio::join!(server, client);
        (server.unwrap(), client.unwrap())
    }

    async fn proxy(client: &Connection) -> PointeurProxy<'static> {
        PointeurProxy::builder(client)
            .destination("net.sevenportals.Pointeur")
            .unwrap()
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn publishes_initial_state() {
        let (tx, _rx) = mpsc::channel(4);
        let (_server, client) = connect(Service::new(tx)).await;
        let proxy = proxy(&client).await;
        assert_eq!(proxy.api_version().await.unwrap(), API_VERSION);
        assert_eq!(proxy.spot_state().await.unwrap(), "off");
        assert!(proxy.devices().await.unwrap().is_empty());
        assert!(proxy.details().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn forwards_requests() {
        let (tx, mut rx) = mpsc::channel(4);
        let (_server, client) = connect(Service::new(tx)).await;
        let proxy = proxy(&client).await;

        proxy.set_spot_active(true).await.unwrap();
        assert_eq!(rx.recv().await, Some(Request::SetSpot(true)));

        proxy.toggle_spot().await.unwrap();
        assert_eq!(
            rx.recv().await,
            Some(Request::SetSpot(true)),
            "toggle from the published state (off)"
        );
    }

    #[tokio::test]
    async fn timer_requests() {
        let (tx, mut rx) = mpsc::channel(4);
        let (server, client) = connect(Service::new(tx)).await;
        let proxy = proxy(&client).await;
        let iface = server
            .object_server()
            .interface::<_, Service>(OBJECT_PATH)
            .await
            .unwrap();

        proxy.start_timer().await.unwrap();
        assert_eq!(rx.recv().await, Some(Request::StartTimer));

        assert!(proxy.test_vibration("2").await.is_err(), "no presenter");
        iface
            .get_mut()
            .await
            .update_devices(vec![("Spotlight".into(), 0x046d, 0xc53e)]);
        assert!(proxy.test_vibration("9").await.is_err(), "bad pattern");
        proxy.test_vibration("2").await.unwrap();
        assert_eq!(
            rx.recv().await,
            Some(Request::TestVibration(Pattern::Pulses(2)))
        );

        assert_eq!(
            iface.get_mut().await.update_timer("running", 42),
            (true, true)
        );
        assert_eq!(proxy.timer_state().await.unwrap(), "running");
        assert_eq!(proxy.timer_started().await.unwrap(), 42);
    }

    #[tokio::test]
    async fn publishes_updates() {
        let (tx, mut rx) = mpsc::channel(4);
        let (server, client) = connect(Service::new(tx)).await;
        let proxy = proxy(&client).await;

        let iface = server
            .object_server()
            .interface::<_, Service>(OBJECT_PATH)
            .await
            .unwrap();
        {
            let mut svc = iface.get_mut().await;
            assert!(svc.update_spot("manual"));
            assert!(!svc.update_spot("manual"), "no change, no signal");
            assert!(svc.update_spot("pointing"));
            assert!(svc.update_devices(vec![("Spotlight".into(), 0x046d, 0xc53e)]));
            assert!(svc.update_details(Details {
                model: "Logitech Spotlight (USB receiver)".into(),
                connection: "USB receiver".into(),
                firmware: vec!["BOT 26.00.B0014".into()],
                battery_level: Some(80),
                battery_status: "discharging".into(),
                ..Default::default()
            }));
        }
        assert_eq!(proxy.spot_state().await.unwrap(), "pointing");
        assert_eq!(
            proxy.devices().await.unwrap(),
            vec![("Spotlight".to_owned(), 0x046d, 0xc53e)]
        );
        let details = proxy.details().await.unwrap();
        assert_eq!(
            String::try_from(details["connection"].clone()).unwrap(),
            "USB receiver"
        );
        assert_eq!(u32::try_from(details["battery-level"].clone()).unwrap(), 80);
        assert!(
            !details.contains_key("unit-id"),
            "unknown values are left out"
        );

        proxy.toggle_spot().await.unwrap();
        assert_eq!(rx.recv().await, Some(Request::SetSpot(false)));
    }
}
