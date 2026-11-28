//! Pointing modes (docs/ARCHITECTURE.md §7): which are on, in what order, and the current
//! one. A double-click of the top button moves to the next mode that is on. Pure
//! logic: the settings are read and written by the caller.

// SPDX-License-Identifier: Apache-2.0

use pointeur_dbus::i18n::gettext;

/// Modes the extension can draw, in default order. Others in the settings (from a newer
/// version) are ignored.
pub const IMPLEMENTED: [&str; 4] = ["spotlight", "magnifier", "laser", "squarelight"];

pub fn label(mode: &str) -> String {
    match mode {
        "magnifier" => gettext("Magnifier"),
        "laser" => gettext("Laser"),
        "squarelight" => gettext("Squarelight"),
        _ => gettext("Spotlight"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modes {
    /// Modes that are on, in cycle order; never empty.
    on: Vec<&'static str>,
    /// `mode` as set, which may name a mode that is off.
    current: String,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            on: IMPLEMENTED.to_vec(),
            current: IMPLEMENTED[0].to_owned(),
        }
    }
}

impl Modes {
    /// From `modes`: (mode, on), in order.
    pub fn set_list(&mut self, list: &[(String, bool)]) {
        let mut on: Vec<&'static str> = Vec::new();
        for (name, enabled) in list {
            if let Some(&m) = IMPLEMENTED.iter().find(|m| *m == name)
                && *enabled
                && !on.contains(&m)
            {
                on.push(m);
            }
        }
        if on.is_empty() {
            on.push(IMPLEMENTED[0]);
        }
        self.on = on;
    }

    /// From `mode`.
    pub fn set_current(&mut self, mode: &str) {
        mode.clone_into(&mut self.current);
    }

    /// The modes that are on, in order.
    pub fn on(&self) -> &[&'static str] {
        &self.on
    }

    /// The mode in use: the current one if it's on, else the first that is.
    pub fn effective(&self) -> &'static str {
        self.on
            .iter()
            .find(|m| **m == self.current)
            .copied()
            .unwrap_or(self.on[0])
    }

    /// If `mode` must be rewritten to stay on a mode that is on, the value to write.
    pub fn correction(&self) -> Option<&'static str> {
        let effective = self.effective();
        (effective != self.current).then_some(effective)
    }

    /// The mode a double-click switches to, or `None` if only one is on.
    pub fn next(&self) -> Option<&'static str> {
        if self.on.len() < 2 {
            return None;
        }
        let i = self.on.iter().position(|m| *m == self.effective())?;
        Some(self.on[(i + 1) % self.on.len()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(list: &[(&str, bool)], current: &str) -> Modes {
        let list: Vec<(String, bool)> = list.iter().map(|&(m, on)| (m.to_owned(), on)).collect();
        let mut m = Modes::default();
        m.set_list(&list);
        m.set_current(current);
        m
    }

    #[test]
    fn cycles_through_the_modes_that_are_on_in_order() {
        let m = modes(
            &[("magnifier", true), ("laser", false), ("spotlight", true)],
            "magnifier",
        );
        assert_eq!(m.on(), ["magnifier", "spotlight"]);
        assert_eq!(m.next(), Some("spotlight"));
        let m = modes(&[("magnifier", true), ("spotlight", true)], "spotlight");
        assert_eq!(m.next(), Some("magnifier"), "wraps around");
    }

    #[test]
    fn one_mode_on_means_no_cycling() {
        let m = modes(&[("spotlight", true), ("magnifier", false)], "spotlight");
        assert_eq!(m.next(), None);
    }

    #[test]
    fn the_current_mode_stays_on_a_mode_that_is_on() {
        let m = modes(&[("spotlight", true), ("magnifier", false)], "magnifier");
        assert_eq!(m.effective(), "spotlight");
        assert_eq!(m.correction(), Some("spotlight"));
        let m = modes(&[("spotlight", true), ("magnifier", true)], "magnifier");
        assert_eq!(m.correction(), None);
    }

    #[test]
    fn ignores_unknown_modes_and_never_has_none() {
        // A mode from a newer version is ignored; nothing on falls back to the spotlight.
        let m = modes(&[("bogus", true)], "bogus");
        assert_eq!(m.on(), ["spotlight"]);
        assert_eq!(m.effective(), "spotlight");
        let m = modes(&[], "spotlight");
        assert_eq!(m.on(), ["spotlight"]);
    }
}
