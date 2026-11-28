//! Everything that follows pointeurd: whether it runs, which presenter is connected,
//! its battery and details (Presenter tab and its Device Details dialog), the Test on
//! Screen switch (Pointer tab), and calls into the daemon (and its timer state).
//! Uses GIO's D-Bus so it lives on the GTK main loop.

// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use adw::{gio, glib};
use pointeur_dbus::i18n::{fill, gettext, n_};
use pointeur_dbus::{BUS_NAME, DeviceTuple, INTERFACE, OBJECT_PATH};

/// The widgets that follow pointeurd. They stay alive as long as `preview` (on the
/// main window) does.
pub struct LiveWidgets {
    /// Test on Screen switch (Pointer tab).
    pub preview: adw::SwitchRow,
    /// "Presenter" group (Presenter tab) and "Details" (Device Details dialog).
    pub presenter: adw::PreferencesGroup,
    pub details: adw::PreferencesGroup,
    pub daemon: Daemon,
}

/// Calls methods of pointeurd.
#[derive(Clone)]
pub struct Daemon(Weak<Status>);

impl Daemon {
    /// A property of pointeurd, if it runs (e.g. "TimerState").
    pub fn property<T: glib::variant::FromVariant>(&self, name: &str) -> Option<T> {
        let state = self.0.upgrade()?;
        let proxy = state.proxy.borrow();
        let proxy = proxy.as_ref().filter(|p| p.name_owner().is_some())?;
        proxy.cached_property(name)?.get()
    }

    pub fn call(
        &self,
        method: &str,
        args: Option<&glib::Variant>,
        done: impl FnOnce(Result<(), glib::Error>) + 'static,
    ) {
        let proxy = self
            .0
            .upgrade()
            .and_then(|s| s.proxy.borrow().clone())
            .filter(|p| p.name_owner().is_some());
        let Some(proxy) = proxy else {
            done(Err(glib::Error::new(
                gio::IOErrorEnum::NotConnected,
                &gettext("Pointeur isn't running."),
            )));
            return;
        };
        let method_name = method.to_owned();
        proxy.call(
            method,
            args,
            gio::DBusCallFlags::NONE,
            -1,
            None::<&gio::Cancellable>,
            move |result| {
                if let Err(e) = &result {
                    glib::g_warning!("pointeur-prefs", "{method_name}: {e}");
                }
                done(result.map(|_| ()));
            },
        );
    }
}

pub fn live_widgets() -> LiveWidgets {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Presenter"))
        .build();

    let presenter = adw::ActionRow::builder()
        .title(gettext("Connecting…"))
        .build();
    presenter.add_prefix(&gtk::Image::from_icon_name(
        "net.sevenportals.Pointeur-symbolic",
    ));
    let battery = adw::ActionRow::builder()
        .title(gettext("Battery"))
        .visible(false)
        .build();
    let spot = adw::SwitchRow::builder()
        .title(gettext("Test on Screen"))
        .subtitle(gettext("Press Esc to turn it off"))
        .sensitive(false)
        .build();
    group.add(&presenter);
    group.add(&battery);

    let details = adw::PreferencesGroup::builder()
        .title(gettext("Details"))
        .visible(false)
        .build();
    let detail_row = |title: &str| {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle_selectable(true)
            .css_classes(["property"])
            .build();
        details.add(&row);
        row
    };
    let firmware = detail_row("Firmware");
    let unit_id = detail_row("Unit ID");
    let model_id = detail_row("Model ID");

    let state = Rc::new(Status {
        presenter,
        batteries: [battery],
        spot,
        details: details.clone(),
        firmware,
        unit_id,
        model_id,
        proxy: Default::default(),
        updating: Cell::new(false),
    });

    // The widget owns the status: the D-Bus callbacks only hold weak references, so
    // without this it would be dropped once setup finishes. Released on destroy.
    state.spot.connect_destroy({
        let state = state.clone();
        move |_| {
            state.proxy.replace(None);
        }
    });

    // Flip the spot when the user toggles the switch (not when we update it).
    state.spot.connect_active_notify({
        let state = Rc::downgrade(&state);
        move |row| {
            let Some(state) = state.upgrade() else { return };
            if state.updating.get() {
                return;
            }
            if let Some(proxy) = state.proxy.borrow().as_ref() {
                proxy.call(
                    "SetSpotActive",
                    Some(&(row.is_active(),).to_variant()),
                    gio::DBusCallFlags::NONE,
                    -1,
                    None::<&gio::Cancellable>,
                    |_| {},
                );
            }
        }
    });

    // Never sit on "Connecting…" silently.
    glib::timeout_add_seconds_local_once(5, {
        let state = Rc::downgrade(&state);
        move || {
            if let Some(state) = state.upgrade()
                && state.proxy.borrow().is_none()
            {
                state.presenter.set_title(&gettext("Waiting for Pointeur…"));
                state.presenter.set_subtitle(
                    "pointeurd isn't answering. Check: systemctl --user status pointeurd",
                );
            }
        }
    });

    glib::spawn_future_local({
        let state = state.clone();
        async move {
            // Auto-start allowed: opening Pointeur starts pointeurd if it isn't running
            // (D-Bus activation maps the name to pointeurd.service).
            match gio::DBusProxy::for_bus_future(
                gio::BusType::Session,
                gio::DBusProxyFlags::NONE,
                None,
                BUS_NAME,
                OBJECT_PATH,
                INTERFACE,
            )
            .await
            {
                Ok(proxy) => {
                    // `_local` variants: GTK state lives on this thread only.
                    proxy.connect_local("g-properties-changed", false, {
                        let state = Rc::downgrade(&state);
                        move |_| {
                            if let Some(state) = state.upgrade() {
                                state.refresh();
                            }
                            None
                        }
                    });
                    proxy.connect_notify_local(Some("g-name-owner"), {
                        let state = Rc::downgrade(&state);
                        move |_, _| {
                            if let Some(state) = state.upgrade() {
                                state.refresh();
                            }
                        }
                    });
                    state.proxy.replace(Some(proxy));
                    state.refresh();
                }
                Err(e) => state.presenter.set_title(&fill(
                    &gettext("Can't reach Pointeur: {error}"),
                    &[("error", &e.to_string())],
                )),
            }
        }
    });
    LiveWidgets {
        preview: state.spot.clone(),
        presenter: group,
        details,
        daemon: Daemon(Rc::downgrade(&state)),
    }
}

pub struct Status {
    presenter: adw::ActionRow,
    batteries: [adw::ActionRow; 1],
    spot: adw::SwitchRow,
    details: adw::PreferencesGroup,
    firmware: adw::ActionRow,
    unit_id: adw::ActionRow,
    model_id: adw::ActionRow,
    proxy: std::cell::RefCell<Option<gio::DBusProxy>>,
    /// Set while we update the switch from D-Bus, so that isn't sent back.
    updating: Cell<bool>,
}

impl Status {
    fn refresh(&self) {
        let proxy = self.proxy.borrow();
        let Some(proxy) = proxy.as_ref().filter(|p| p.name_owner().is_some()) else {
            self.presenter.set_title(&gettext("Pointeur Isn't Running"));
            self.presenter
                .set_subtitle(&gettext("Close and reopen this window to start it again"));
            self.set_spot(false, false);
            for b in &self.batteries {
                b.set_visible(false);
            }
            self.details.set_visible(false);
            return;
        };

        let devices: Vec<DeviceTuple> = proxy
            .cached_property("Devices")
            .and_then(|v| v.get())
            .unwrap_or_default();
        let mut names: Vec<String> = devices.into_iter().map(|(name, _, _)| name).collect();
        names.dedup(); // the same presenter during a USB/Bluetooth handover
        let details = proxy
            .cached_property("Details")
            .map(|v| glib::VariantDict::new(Some(&v)))
            .unwrap_or_default();
        let text = |key: &str| details.lookup::<String>(key).ok().flatten();
        if names.is_empty() {
            self.presenter.set_title(&gettext("No Presenter Connected"));
            self.presenter
                .set_subtitle(&gettext("Plug in the receiver or connect over Bluetooth"));
        } else {
            self.presenter.set_title(&names.join(", "));
            match text("connection") {
                // The connection comes from pointeurd in English.
                Some(c) => self.presenter.set_subtitle(&fill(
                    &gettext("Connected via {connection}"),
                    &[("connection", &gettext(c))],
                )),
                None => self.presenter.set_subtitle(&gettext("Connected")),
            }
        }

        match details.lookup::<u32>("battery-level").ok().flatten() {
            Some(level) => {
                let status = text("battery-status").unwrap_or_default();
                for b in &self.batteries {
                    b.set_subtitle(&battery_text(level, &status));
                    b.set_visible(true);
                }
            }
            None => {
                for b in &self.batteries {
                    b.set_visible(false);
                }
            }
        }

        let firmware = details
            .lookup::<Vec<String>>("firmware")
            .ok()
            .flatten()
            .unwrap_or_default();
        let mut any = false;
        for (row, value) in [
            (
                &self.firmware,
                (!firmware.is_empty()).then(|| firmware.join(", ")),
            ),
            (&self.unit_id, text("unit-id")),
            (&self.model_id, text("model-id")),
        ] {
            row.set_visible(value.is_some());
            row.set_subtitle(value.as_deref().unwrap_or_default());
            any |= value.is_some();
        }
        self.details.set_visible(any);

        let active = proxy
            .cached_property("SpotState")
            .and_then(|v| v.get::<String>())
            .is_some_and(|state| state != "off");
        self.set_spot(active, true);
    }

    fn set_spot(&self, active: bool, sensitive: bool) {
        self.updating.set(true);
        self.spot.set_active(active);
        self.spot.set_sensitive(sensitive);
        self.updating.set(false);
    }
}

/// Words pointeurd sends in English, shown translated: connections and battery
/// statuses (marked here so they're extracted for translation).
#[allow(dead_code)] // only read by the translation tools
const FROM_POINTEURD: [&str; 6] = [
    n_("USB receiver"),
    n_("Bluetooth"),
    n_("charging"),
    n_("almost full"),
    n_("full"),
    n_("error"),
];

fn battery_text(level: u32, status: &str) -> String {
    match status {
        "" | "discharging" => fill(&gettext("{level} %"), &[("level", &level.to_string())]),
        // The status comes from pointeurd in English (see FROM_POINTEURD).
        other => fill(
            &gettext("{level} % · {status}"),
            &[("level", &level.to_string()), ("status", &gettext(other))],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_reads_well() {
        assert_eq!(battery_text(80, "discharging"), "80 %");
        assert_eq!(battery_text(55, "charging"), "55 % · charging");
    }
}
