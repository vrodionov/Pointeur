//! The pointing modes as the preferences see them (docs/ARCHITECTURE.md §9): the `modes`
//! list (every mode, in cycle order, on or off) and the current `mode`.

// SPDX-License-Identifier: Apache-2.0

use adw::prelude::*;
use adw::{gio, glib};
use pointeur_dbus::i18n::gettext;

pub const MODES_KEY: &str = "modes";
pub const MODE_KEY: &str = "mode";

/// Modes the extension can draw: the only ones shown (a newer version may add more).
pub const SHOWN: [&str; 4] = ["spotlight", "magnifier", "laser", "squarelight"];

pub fn label(mode: &str) -> String {
    match mode {
        "magnifier" => gettext("Magnifier"),
        "laser" => gettext("Laser"),
        "squarelight" => gettext("Squarelight"),
        _ => gettext("Spotlight"),
    }
}

/// `modes`: (mode, on).
pub type List = Vec<(String, bool)>;

pub fn read(s: &gio::Settings) -> List {
    s.value(MODES_KEY).get().unwrap_or_default()
}

pub fn write(s: &gio::Settings, list: &List) {
    if let Err(e) = s.set_value(MODES_KEY, &list.to_variant()) {
        glib::g_warning!("pointeur-prefs", "can't save the modes: {e}");
    }
}

/// The shown modes in cycle order, with whether each is on. Shown modes missing from
/// the list come last, off.
pub fn shown(list: &List) -> Vec<(&'static str, bool)> {
    let mut out: Vec<(&'static str, bool)> = list
        .iter()
        .filter_map(|(name, on)| SHOWN.iter().find(|m| *m == name).map(|&m| (m, *on)))
        .collect();
    for m in SHOWN {
        if !out.iter().any(|(n, _)| *n == m) {
            out.push((m, false));
        }
    }
    out
}

pub fn is_on(list: &List, mode: &str) -> bool {
    shown(list).iter().any(|&(m, on)| m == mode && on)
}

/// Whether `mode` is the only shown mode that is on (so it can't be switched off).
pub fn is_last_on(list: &List, mode: &str) -> bool {
    let on: Vec<&str> = shown(list)
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(m, _)| m)
        .collect();
    on == [mode]
}

/// The list with `mode` switched on or off; `None` if that would leave no mode on.
pub fn with_on(list: &List, mode: &str, on: bool) -> Option<List> {
    if !on && is_last_on(list, mode) {
        return None;
    }
    let mut list = normalized(list);
    for (m, o) in &mut list {
        if m == mode {
            *o = on;
        }
    }
    Some(list)
}

/// The list with `mode` moved one place up or down among the shown modes.
pub fn with_moved(list: &List, mode: &str, up: bool) -> List {
    let mut list = normalized(list);
    let shown_at: Vec<usize> = (0..list.len())
        .filter(|&i| SHOWN.contains(&list[i].0.as_str()))
        .collect();
    if let Some(k) = shown_at.iter().position(|&i| list[i].0 == mode) {
        let other = if up {
            k.checked_sub(1)
        } else {
            Some(k + 1).filter(|&j| j < shown_at.len())
        };
        if let Some(j) = other {
            list.swap(shown_at[k], shown_at[j]);
        }
    }
    list
}

/// The list with every shown mode present (missing ones appended, off).
fn normalized(list: &List) -> List {
    let mut list = list.clone();
    for m in SHOWN {
        if !list.iter().any(|(n, _)| n == m) {
            list.push((m.to_owned(), false));
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[(&str, bool)]) -> List {
        items.iter().map(|&(m, on)| (m.to_owned(), on)).collect()
    }

    #[test]
    fn shows_implemented_modes_in_order() {
        let l = list(&[
            ("bogus", true),
            ("magnifier", true),
            ("laser", false),
            ("spotlight", false),
        ]);
        assert_eq!(
            shown(&l),
            [
                ("magnifier", true),
                ("laser", false),
                ("spotlight", false),
                ("squarelight", false)
            ]
        );
        assert_eq!(
            shown(&list(&[("magnifier", true)])),
            [
                ("magnifier", true),
                ("spotlight", false),
                ("laser", false),
                ("squarelight", false)
            ],
            "missing modes come last, off"
        );
    }

    #[test]
    fn the_last_mode_on_stays_on() {
        let l = list(&[
            ("spotlight", true),
            ("magnifier", false),
            ("laser", false),
            ("squarelight", false),
        ]);
        assert!(is_last_on(&l, "spotlight"));
        assert_eq!(with_on(&l, "spotlight", false), None);
        let on = with_on(&l, "magnifier", true).unwrap();
        assert_eq!(
            on,
            list(&[
                ("spotlight", true),
                ("magnifier", true),
                ("laser", false),
                ("squarelight", false)
            ])
        );
        assert_eq!(
            with_on(&on, "spotlight", false).unwrap(),
            list(&[
                ("spotlight", false),
                ("magnifier", true),
                ("laser", false),
                ("squarelight", false)
            ])
        );
    }

    #[test]
    fn moves_among_shown_modes_and_keeps_others_in_place() {
        // "bogus" isn't shown: it keeps its place while the others swap around it.
        let l = list(&[
            ("spotlight", true),
            ("bogus", false),
            ("magnifier", true),
            ("laser", true),
            ("squarelight", false),
        ]);
        let up = with_moved(&l, "magnifier", true);
        assert_eq!(
            up,
            list(&[
                ("magnifier", true),
                ("bogus", false),
                ("spotlight", true),
                ("laser", true),
                ("squarelight", false),
            ])
        );
        assert_eq!(with_moved(&up, "magnifier", true), up, "already first");
        assert_eq!(with_moved(&l, "squarelight", false), l, "already last");
    }

    #[test]
    fn default_list_is_valid() {
        let schema = include_str!("../../../data/net.sevenportals.Pointeur.gschema.xml");
        let start = schema.find("name=\"modes\"").unwrap();
        let rest = &schema[start..];
        let default = &rest[rest.find("<default>").unwrap() + 9..rest.find("</default>").unwrap()];
        let l: List = glib::Variant::parse(Some(glib::VariantTy::new("a(sb)").unwrap()), default)
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(l.len(), 4, "every mode is listed");
        assert!(
            ["spotlight", "magnifier", "laser"]
                .iter()
                .all(|m| is_on(&l, m)),
            "spotlight, magnifier and laser start on"
        );
        assert!(!is_on(&l, "squarelight"), "squarelight starts off");
    }
}
