//! The Presenter tab (docs/ARCHITECTURE.md §9): the connected presenter, which pointing
//! modes a double-click cycles through and in what order, and pointing behavior.

// SPDX-License-Identifier: Apache-2.0

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};

use crate::modes::{self, MODES_KEY};
use pointeur_dbus::i18n::gettext;

/// `device`: the live Presenter group (daemon.rs); `details`: the Device Details dialog,
/// and `known`, its content (shown once there are details).
pub fn page(
    settings: &gio::Settings,
    device: &adw::PreferencesGroup,
    details: &adw::Dialog,
    known: &adw::PreferencesGroup,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let details_row = adw::ActionRow::builder()
        .title(gettext("Device Details"))
        .activatable(true)
        .build();
    details_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    // Strong: nothing else keeps the dialog alive between showings.
    let details = details.clone();
    details_row.connect_activated(move |row| details.present(Some(row)));
    // No details yet (no presenter, or HID++ still asking): no empty dialog.
    known
        .bind_property("visible", &details_row, "visible")
        .sync_create()
        .build();
    device.add(&details_row);
    page.add(device);
    page.add(&sequence_group(settings));

    let behavior = adw::PreferencesGroup::builder()
        .title(gettext("Behavior"))
        .build();
    let hide = adw::SwitchRow::builder()
        .title(gettext("Hide Cursor While Pointing"))
        .subtitle(gettext(
            "It stays visible when the pointer is switched on by hand. The laser always hides it.",
        ))
        .build();
    settings.bind("hide-cursor", &hide, "active").build();
    behavior.add(&hide);
    let motion = adw::SwitchRow::builder()
        .title(gettext("Direct Pointer Motion"))
        .subtitle(gettext(
            "Follows the presenter's motion directly, without acceleration. Best for the laser and Bluetooth.",
        ))
        .build();
    settings
        .bind("pointer-motion", &motion, "active")
        .mapping(|v, _| Some((v.get::<String>()? != "native").to_value()))
        .set_mapping(|v, _| {
            let on: bool = v.get().ok()?;
            Some(if on { "pointeur" } else { "native" }.to_variant())
        })
        .build();
    behavior.add(&motion);
    page.add(&behavior);
    page
}

/// One row per mode, in cycle order: a check (on/off) and Move Up/Down buttons. Rebuilt
/// whenever `modes` changes.
fn sequence_group(settings: &gio::Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Pointing Modes"))
        .description(
            gettext("Double-click the presenter's top button to switch between the modes that are on, in this order."),
        )
        .build();
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    let rebuild = glib::clone!(
        #[weak]
        group,
        #[strong]
        rows,
        move |s: &gio::Settings| {
            for row in rows.borrow_mut().drain(..) {
                group.remove(&row);
            }
            let list = modes::read(s);
            let shown = modes::shown(&list);
            for (i, &(mode, on)) in shown.iter().enumerate() {
                let row = mode_row(s, &list, mode, on, i == 0, i + 1 == shown.len());
                group.add(&row);
                rows.borrow_mut().push(row);
            }
        }
    );
    rebuild(settings);
    settings.connect_changed(Some(MODES_KEY), move |s, _| rebuild(s));
    group
}

fn mode_row(
    s: &gio::Settings,
    list: &modes::List,
    mode: &'static str,
    on: bool,
    first: bool,
    last: bool,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(modes::label(mode)).build();
    let check = gtk::CheckButton::builder()
        .active(on)
        .valign(gtk::Align::Center)
        // The last mode on can't be switched off.
        .sensitive(!modes::is_last_on(list, mode))
        .build();
    check.connect_toggled(glib::clone!(
        #[strong]
        s,
        move |check| {
            // Deferred: writing rebuilds the rows, this one included.
            let (s, on) = (s.clone(), check.is_active());
            glib::idle_add_local_once(move || {
                if let Some(list) = modes::with_on(&modes::read(&s), mode, on) {
                    modes::write(&s, &list);
                }
            });
        }
    ));
    row.add_prefix(&check);
    row.set_activatable_widget(Some(&check));

    for (icon, tooltip, up, enabled) in [
        ("go-up-symbolic", gettext("Move Up"), true, !first),
        ("go-down-symbolic", gettext("Move Down"), false, !last),
    ] {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .sensitive(enabled)
            .build();
        button.connect_clicked(glib::clone!(
            #[strong]
            s,
            move |_| {
                let s = s.clone();
                glib::idle_add_local_once(move || {
                    modes::write(&s, &modes::with_moved(&modes::read(&s), mode, up));
                });
            }
        ));
        row.add_suffix(&button);
    }
    row
}
