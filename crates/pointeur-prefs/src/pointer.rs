//! The Pointer tab (docs/ARCHITECTURE.md §9): pick a pointing mode, then its look. Picking
//! a mode that is in use also makes it the current one, so Test on Screen shows what
//! is being edited.

// SPDX-License-Identifier: Apache-2.0

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};

use crate::modes::{self, MODE_KEY, MODES_KEY};
use crate::stepper::{Key, Scale, slider_row, stepper_row};
use crate::window::color_row;
use pointeur_dbus::i18n::{fill, gettext, n_};

/// Modes with dimming: the ones "Same dimming in every mode" ties together.
const DIMMING_MODES: [&str; 3] = ["spotlight", "magnifier", "squarelight"];
const LINKED_KEY: &str = "dimming-linked";
const SPEED_LINKED_KEY: &str = "speed-linked";

const PERCENT: Scale = Scale {
    min: 0.0,
    max: 100.0,
    step: 5.0,
    digits: 0,
    unit: n_(" %"),
};
const SIZE: Scale = Scale {
    min: 5.0,
    max: 100.0,
    step: 5.0,
    digits: 0,
    unit: n_(" %"),
};

/// `test`: the Test on Screen switch (it follows pointeurd, see daemon.rs).
pub fn page(settings: &gio::Settings, test: &adw::SwitchRow) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    let selector = adw::ToggleGroup::builder()
        .homogeneous(true)
        .margin_bottom(6)
        .build();
    for m in modes::SHOWN {
        selector.add(
            adw::Toggle::builder()
                .name(m)
                .label(modes::label(m))
                .build(),
        );
    }
    let selector_group = adw::PreferencesGroup::new();
    selector_group.add(&selector);
    page.add(&selector_group);

    let use_row = adw::SwitchRow::builder()
        .title(gettext("Use This Mode"))
        .subtitle(gettext(
            "Double-click the presenter's top button to switch between the modes in use",
        ))
        .build();
    let mode_group = adw::PreferencesGroup::new();
    mode_group.add(&use_row);
    mode_group.add(test);
    page.add(&mode_group);

    let mut looks: Vec<(&str, Vec<adw::PreferencesGroup>)> = vec![
        ("spotlight", spotlight(settings)),
        ("magnifier", magnifier(settings)),
        ("laser", laser(settings)),
        ("squarelight", squarelight(settings)),
    ];
    for (mode, groups) in &mut looks {
        groups.push(motion_group(settings, mode));
    }
    for (_, groups) in &looks {
        for g in groups {
            page.add(g);
        }
    }

    let selected = Rc::new(RefCell::new(String::new()));
    link(settings, &selected, &DIMMING_LINK);
    link(settings, &selected, &SPEED_LINK);

    // Settings → widgets; `updating` keeps that from being written back.
    let updating = Rc::new(Cell::new(false));
    let refresh = glib::clone!(
        #[weak]
        use_row,
        #[weak]
        test,
        #[strong]
        selected,
        #[strong]
        updating,
        move |s: &gio::Settings| {
            let list = modes::read(s);
            let mode = selected.borrow();
            let on = modes::is_on(&list, &mode);
            updating.set(true);
            use_row.set_active(on);
            updating.set(false);
            use_row.set_sensitive(!modes::is_last_on(&list, &mode));
            // Off modes can't be shown: testing would show another one.
            test.set_visible(on);
        }
    );

    // While the page is set up, showing a mode must not change the current one (it may
    // be a mode this version doesn't show).
    let starting = Rc::new(Cell::new(true));
    let select = glib::clone!(
        #[strong]
        settings,
        #[strong]
        selected,
        #[strong]
        refresh,
        #[strong]
        starting,
        move |mode: &str| {
            mode.clone_into(&mut selected.borrow_mut());
            for (m, groups) in &looks {
                for g in groups {
                    g.set_visible(*m == mode);
                }
            }
            if !starting.get()
                && modes::is_on(&modes::read(&settings), mode)
                && settings.string(MODE_KEY) != mode
            {
                let _ = settings.set_string(MODE_KEY, mode);
            }
            refresh(&settings);
        }
    );

    use_row.connect_active_notify(glib::clone!(
        #[strong]
        settings,
        #[strong]
        selected,
        #[strong]
        updating,
        #[strong]
        select,
        move |row| {
            if updating.get() {
                return;
            }
            let mode = selected.borrow().clone();
            if let Some(list) = modes::with_on(&modes::read(&settings), &mode, row.is_active()) {
                modes::write(&settings, &list);
            }
            // Switched on: it becomes the current mode.
            select(&mode);
        }
    ));

    selector.connect_active_name_notify(glib::clone!(
        #[strong]
        select,
        move |group| {
            if let Some(name) = group.active_name() {
                select(&name);
            }
        }
    ));

    // The current mode changed without a click on its tab (this mode was switched off,
    // a double-click, the tray): the tabs stay where they are (a tab is what is being
    // edited), and a toast says which mode is current now.
    let shown_toast: Rc<RefCell<Option<adw::Toast>>> = Rc::default();
    // Outside the clone! block: xgettext doesn't look into macros.
    let current_mode = gettext("Current mode: {mode}");
    settings.connect_changed(
        Some(MODE_KEY),
        glib::clone!(
            #[weak]
            selector,
            #[strong]
            selected,
            #[strong]
            current_mode,
            move |s, _| {
                let mode = s.string(MODE_KEY);
                if *selected.borrow() == mode.as_str() {
                    return;
                }
                let Some(overlay) = selector
                    .ancestor(adw::ToastOverlay::static_type())
                    .and_downcast::<adw::ToastOverlay>()
                else {
                    return;
                };
                if let Some(old) = shown_toast.borrow_mut().take() {
                    old.dismiss();
                }
                let toast = adw::Toast::builder()
                    .title(fill(&current_mode, &[("mode", &modes::label(&mode))]))
                    .timeout(3)
                    .build();
                overlay.add_toast(toast.clone());
                shown_toast.replace(Some(toast));
            }
        ),
    );
    settings.connect_changed(Some(MODES_KEY), move |s, _| refresh(s));

    let current = settings.string(MODE_KEY);
    let first = if modes::SHOWN.contains(&current.as_str()) {
        current.to_string()
    } else {
        modes::SHOWN[0].to_owned()
    };
    selector.set_active_name(Some(&first));
    select(&first);
    starting.set(false);
    page
}

fn spotlight(s: &gio::Settings) -> Vec<adw::PreferencesGroup> {
    let look = adw::PreferencesGroup::builder()
        .title(gettext("Appearance"))
        .build();
    look.add(&slider_row(
        s,
        Key::Int("spotlight-size"),
        SIZE,
        &gettext("Size"),
        &gettext("Percentage of screen height"),
    ));
    for row in dimming_rows(s, "spotlight") {
        look.add(&row);
    }
    look.add(&border_row(s, "spotlight"));
    vec![look]
}

fn magnifier(s: &gio::Settings) -> Vec<adw::PreferencesGroup> {
    let look = adw::PreferencesGroup::builder()
        .title(gettext("Appearance"))
        .build();
    look.add(&slider_row(
        s,
        Key::Int("magnifier-size"),
        SIZE,
        &gettext("Size"),
        &gettext("Percentage of screen height"),
    ));
    look.add(&stepper_row(
        s,
        Key::Double("magnifier-factor"),
        Scale {
            min: 1.25,
            max: 4.0,
            step: 0.25,
            digits: 2,
            unit: "×",
        },
        &gettext("Magnification"),
        "",
    ));
    let sharpen = adw::SwitchRow::builder()
        .title(gettext("Sharpen"))
        .subtitle(gettext("Sharpen text and edges"))
        .build();
    s.bind("magnifier-sharpen", &sharpen, "active").build();
    look.add(&sharpen);
    for row in dimming_rows(s, "magnifier") {
        look.add(&row);
    }
    look.add(&border_row(s, "magnifier"));
    vec![look]
}

fn laser(s: &gio::Settings) -> Vec<adw::PreferencesGroup> {
    let look = adw::PreferencesGroup::builder()
        .title(gettext("Appearance"))
        .build();
    look.add(&stepper_row(
        s,
        Key::Int("laser-size"),
        Scale {
            min: 4.0,
            max: 40.0,
            step: 2.0,
            digits: 0,
            unit: n_(" px"),
        },
        &gettext("Dot Size"),
        "",
    ));
    const COLORS: [(&str, &str); 2] = [("red", n_("Red")), ("green", n_("Green"))];
    let color = adw::ComboRow::builder()
        .title(gettext("Color"))
        .model(&gtk::StringList::new(
            &COLORS
                .map(|(_, l)| gettext(l))
                .each_ref()
                .map(String::as_str),
        ))
        .build();
    s.bind("laser-color", &color, "selected")
        .mapping(|v, _| {
            let id: String = v.get()?;
            let i = COLORS.iter().position(|(c, _)| *c == id).unwrap_or(0) as u32;
            Some(i.to_value())
        })
        .set_mapping(|v, _| {
            let i: u32 = v.get().ok()?;
            COLORS.get(i as usize).map(|(c, _)| c.to_variant())
        })
        .build();
    look.add(&color);
    let glow = adw::SwitchRow::builder()
        .title(gettext("Glow"))
        .subtitle(gettext("A soft halo, like a real laser dot"))
        .build();
    s.bind("laser-glow", &glow, "active").build();
    look.add(&glow);
    vec![look]
}

fn squarelight(s: &gio::Settings) -> Vec<adw::PreferencesGroup> {
    let look = adw::PreferencesGroup::builder()
        .title(gettext("Appearance"))
        .build();
    const SELECTIONS: [(&str, &str); 2] =
        [("fixed", n_("Fixed Size")), ("drag", n_("Drag to Select"))];
    let selection = adw::ComboRow::builder()
        .title(gettext("Selection"))
        .model(&gtk::StringList::new(
            &SELECTIONS
                .map(|(_, l)| gettext(l))
                .each_ref()
                .map(String::as_str),
        ))
        .build();
    s.bind("squarelight-selection", &selection, "selected")
        .mapping(|v, _| {
            let id: String = v.get()?;
            let i = SELECTIONS.iter().position(|(c, _)| *c == id).unwrap_or(0) as u32;
            Some(i.to_value())
        })
        .set_mapping(|v, _| {
            let i: u32 = v.get().ok()?;
            SELECTIONS.get(i as usize).map(|(c, _)| c.to_variant())
        })
        .build();
    look.add(&selection);
    let width = slider_row(
        s,
        Key::Int("squarelight-size"),
        Scale {
            min: 10.0,
            max: 90.0,
            step: 5.0,
            digits: 0,
            unit: n_(" %"),
        },
        &gettext("Width"),
        &gettext("Percentage of screen width"),
    );
    look.add(&width);
    const ASPECTS: [(&str, &str); 4] = [
        ("1:1", n_("Square (1:1)")),
        ("4:3", n_("Landscape (4:3)")),
        ("16:9", n_("Wide (16:9)")),
        ("4:1", n_("Strip (4:1)")),
    ];
    let aspect = adw::ComboRow::builder()
        .title(gettext("Aspect Ratio"))
        .subtitle(gettext("Strip suits one table row or one equation"))
        .model(&gtk::StringList::new(
            &ASPECTS
                .map(|(_, l)| gettext(l))
                .each_ref()
                .map(String::as_str),
        ))
        .build();
    s.bind("squarelight-aspect", &aspect, "selected")
        .mapping(|v, _| {
            let id: String = v.get()?;
            let i = ASPECTS.iter().position(|(a, _)| *a == id).unwrap_or(2) as u32;
            Some(i.to_value())
        })
        .set_mapping(|v, _| {
            let i: u32 = v.get().ok()?;
            ASPECTS.get(i as usize).map(|(a, _)| a.to_variant())
        })
        .build();
    look.add(&aspect);
    // Size and aspect only apply to the fixed rectangle.
    let fixed_only = [
        width.upcast_ref::<gtk::Widget>().clone(),
        aspect.clone().upcast(),
    ];
    let sync = move |selection: &adw::ComboRow| {
        let fixed = selection.selected() == 0;
        selection.set_subtitle(&if fixed {
            gettext("Follows the pointer while you hold the button")
        } else {
            gettext("Stays until the next press, Next/Back or Esc")
        });
        for row in &fixed_only {
            row.set_visible(fixed);
        }
    };
    sync(&selection);
    selection.connect_selected_notify(sync);
    for row in dimming_rows(s, "squarelight") {
        look.add(&row);
    }
    look.add(&border_row(s, "squarelight"));
    vec![look]
}

/// The pointer's speed in this mode, when Pointeur moves the cursor (docs/ARCHITECTURE.md §4).
fn motion_group(s: &gio::Settings, mode: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Motion"))
        .build();
    let key: &'static str = match mode {
        "magnifier" => "magnifier-speed",
        "laser" => "laser-speed",
        "squarelight" => "squarelight-speed",
        _ => "spotlight-speed",
    };
    let speed = slider_row(
        s,
        Key::Percent(key),
        Scale {
            min: 25.0,
            max: 300.0,
            step: 5.0,
            digits: 0,
            unit: n_(" %"),
        },
        &gettext("Pointer Speed"),
        &gettext("How fast the pointer follows the presenter"),
    );
    // Only Pointeur's own motion has a speed per mode.
    let sync = glib::clone!(
        #[weak]
        speed,
        move |s: &gio::Settings| speed.set_sensitive(s.string("pointer-motion") != "native")
    );
    sync(s);
    s.connect_changed(Some("pointer-motion"), move |s, _| sync(s));
    group.add(&speed);
    let linked = adw::SwitchRow::builder()
        .title(gettext("Same Pointer Speed in Every Mode"))
        .build();
    s.bind(SPEED_LINKED_KEY, &linked, "active").build();
    group.add(&linked);
    group
}

fn dimming_rows(s: &gio::Settings, mode: &'static str) -> [gtk::Widget; 3] {
    let amount = slider_row(
        s,
        Key::Percent(dimming_key(mode)),
        PERCENT,
        &gettext("Dimming"),
        &gettext("Darkens the surrounding area"),
    );
    let color = color_row(
        s,
        &format!("{mode}-dimming-color"),
        &gettext("Dimming Color"),
    );
    let linked = adw::SwitchRow::builder()
        .title(gettext("Same Dimming in Every Mode"))
        .build();
    s.bind(LINKED_KEY, &linked, "active").build();
    [amount.upcast(), color.upcast(), linked.upcast()]
}

fn dimming_key(mode: &str) -> &'static str {
    match mode {
        "magnifier" => "magnifier-dimming",
        "squarelight" => "squarelight-dimming",
        _ => "spotlight-dimming",
    }
}

/// An expander with an on/off switch: color and width inside.
fn border_row(s: &gio::Settings, mode: &str) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .title(gettext("Border"))
        .show_enable_switch(true)
        .build();
    s.bind(&format!("{mode}-border"), &row, "enable-expansion")
        .build();
    row.add_row(&color_row(
        s,
        &format!("{mode}-border-color"),
        &gettext("Color"),
    ));
    let width_key: &'static str = match mode {
        "magnifier" => "magnifier-border-width",
        "squarelight" => "squarelight-border-width",
        _ => "spotlight-border-width",
    };
    row.add_row(&stepper_row(
        s,
        Key::Int(width_key),
        Scale {
            min: 1.0,
            max: 40.0,
            step: 1.0,
            digits: 0,
            unit: n_(" px"),
        },
        &gettext("Width"),
        "",
    ));
    row
}

/// Settings kept the same in every mode while a switch is on ("Same dimming in every
/// mode", "Same pointer speed in every mode").
struct Link {
    /// The switch (a boolean key).
    switch: &'static str,
    /// The modes that have these settings.
    modes: &'static [&'static str],
    /// A mode's keys, e.g. "laser" → ["laser-speed"].
    keys: fn(&str) -> Vec<String>,
}

const DIMMING_LINK: Link = Link {
    switch: LINKED_KEY,
    modes: &DIMMING_MODES,
    keys: |m| vec![format!("{m}-dimming"), format!("{m}-dimming-color")],
};
const SPEED_LINK: Link = Link {
    switch: SPEED_LINKED_KEY,
    modes: &modes::SHOWN,
    keys: |m| vec![format!("{m}-speed")],
};

/// While the link's switch is on, a change of one mode's settings is copied to the
/// other modes; switching it on copies the selected mode's.
fn link(settings: &gio::Settings, selected: &Rc<RefCell<String>>, link: &'static Link) {
    for &mode in link.modes {
        for key in (link.keys)(mode) {
            settings.connect_changed(Some(&key), move |s, _| {
                if s.boolean(link.switch) {
                    copy_linked(s, link, mode);
                }
            });
            // GSettings only reports changes of keys that were read.
            let _ = settings.value(&key);
        }
    }
    settings.connect_changed(
        Some(link.switch),
        glib::clone!(
            #[strong]
            selected,
            move |s, _| {
                if s.boolean(link.switch) {
                    let from = selected.borrow();
                    let from = link
                        .modes
                        .iter()
                        .find(|m| **m == from.as_str())
                        .unwrap_or(&link.modes[0]);
                    copy_linked(s, link, from);
                }
            }
        ),
    );
}

/// Copies `from`'s settings to the link's other modes (only what differs, so the
/// change notifications this causes end here).
fn copy_linked(s: &gio::Settings, link: &Link, from: &str) {
    let values: Vec<glib::Variant> = (link.keys)(from).iter().map(|k| s.value(k)).collect();
    for to in link.modes.iter().filter(|m| **m != from) {
        for (key, value) in (link.keys)(to).iter().zip(&values) {
            if s.value(key) != *value {
                let _ = s.set_value(key, value);
            }
        }
    }
}
