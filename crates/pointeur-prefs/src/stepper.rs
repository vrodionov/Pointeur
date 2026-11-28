//! Number rows bound to a GSettings key: a stepper (− and + buttons, no text field)
//! for small discrete values, and a slider for percentages.
//!
//! The stepper replaces `AdwSpinRow`, whose text field showed a blinking cursor and a
//! focus outline after clicks; making it non-editable also disabled its buttons.

// SPDX-License-Identifier: Apache-2.0

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use adw::{gio, glib};
use pointeur_dbus::i18n::{fill, gettext};

/// How the setting is stored.
#[derive(Debug, Clone, Copy)]
pub enum Key {
    /// An integer key, shown as is.
    Int(&'static str),
    /// A double key, shown as is.
    Double(&'static str),
    /// A double key from 0 to 1, shown as 0 to 100.
    Percent(&'static str),
}

impl Key {
    pub fn name(self) -> &'static str {
        match self {
            Self::Int(k) | Self::Double(k) | Self::Percent(k) => k,
        }
    }

    fn get(self, s: &gio::Settings) -> f64 {
        match self {
            Self::Int(k) => f64::from(s.int(k)),
            Self::Double(k) => s.double(k),
            Self::Percent(k) => (s.double(k) * 100.0).round(),
        }
    }

    fn set(self, s: &gio::Settings, value: f64) {
        let result = match self {
            Self::Int(k) => s.set_int(k, value.round() as i32),
            Self::Double(k) => s.set_double(k, value),
            Self::Percent(k) => s.set_double(k, value / 100.0),
        };
        if let Err(e) = result {
            glib::g_warning!("pointeur-prefs", "can't set {}: {e}", self.name());
        }
    }
}

/// Range and display of a stepper row.
#[derive(Debug, Clone, Copy)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub digits: usize,
    /// Appended to the number, e.g. " %" or "×".
    pub unit: &'static str,
}

impl Scale {
    /// The next value one step up or down, on the step grid, within the range.
    pub fn stepped(&self, value: f64, up: bool) -> f64 {
        let steps = ((value - self.min) / self.step).round();
        let next = self.min + (steps + if up { 1.0 } else { -1.0 }) * self.step;
        next.clamp(self.min, self.max)
    }

    /// The nearest value on the step grid, within the range.
    pub fn snapped(&self, value: f64) -> f64 {
        let steps = ((value - self.min) / self.step).round();
        (self.min + steps * self.step).clamp(self.min, self.max)
    }

    /// Like `stepped`, but `None` when that doesn't change the value (at a limit).
    pub fn next(&self, value: f64, up: bool) -> Option<f64> {
        let next = self.stepped(value, up);
        ((next - value).abs() > self.step / 1000.0).then_some(next)
    }

    pub fn format(&self, value: f64) -> String {
        format!("{value:.*}{}", self.digits, gettext(self.unit))
    }
}

pub fn stepper_row(
    settings: &gio::Settings,
    key: Key,
    scale: Scale,
    title: &str,
    subtitle: &str,
) -> adw::ActionRow {
    stepper_row_with(
        settings,
        key.name(),
        move |s| key.get(s),
        move |s, v| key.set(s, v),
        move |_, v, up| scale.next(v, up),
        scale,
        title,
        subtitle,
    )
}

/// A stepper row over any value derived from the key `key` (e.g. one field of an
/// array; "" when other keys limit it too), read with `get` and written with `set`. `next(settings, value, up)` gives
/// the value one step up or down, or `None` where the row can't go further (that
/// button is then insensitive); `scale` is used for display.
#[allow(clippy::too_many_arguments)] // one closure per job reads better than a struct here
pub fn stepper_row_with(
    settings: &gio::Settings,
    key: &str,
    get: impl Fn(&gio::Settings) -> f64 + Clone + 'static,
    set: impl Fn(&gio::Settings, f64) + Clone + 'static,
    next: impl Fn(&gio::Settings, f64, bool) -> Option<f64> + Clone + 'static,
    scale: Scale,
    title: &str,
    subtitle: &str,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let label = gtk::Label::builder()
        .css_classes(["numeric"])
        .width_chars(6)
        .xalign(1.0)
        .build();
    let button = |icon: &str, tooltip: String| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .css_classes(["circular", "flat"])
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .build()
    };
    let minus = button(
        "list-remove-symbolic",
        fill(&gettext("Decrease {setting}"), &[("setting", title)]),
    );
    let plus = button(
        "list-add-symbolic",
        fill(&gettext("Increase {setting}"), &[("setting", title)]),
    );
    let suffix = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    suffix.append(&label);
    suffix.append(&minus);
    suffix.append(&plus);
    row.add_suffix(&suffix);

    let update = glib::clone!(
        #[weak]
        label,
        #[weak]
        minus,
        #[weak]
        plus,
        #[strong]
        get,
        #[strong]
        next,
        move |s: &gio::Settings| {
            let value = get(s);
            label.set_label(&scale.format(value));
            minus.set_sensitive(next(s, value, false).is_some());
            plus.set_sensitive(next(s, value, true).is_some());
        }
    );
    update(settings);
    // An empty key: follow every change (when other keys limit the value too).
    settings.connect_changed((!key.is_empty()).then_some(key), move |s, _| update(s));

    for (button, up) in [(&minus, false), (&plus, true)] {
        let (get, set, next) = (get.clone(), set.clone(), next.clone());
        let step = glib::clone!(
            #[strong]
            settings,
            move || {
                if let Some(value) = next(&settings, get(&settings), up) {
                    set(&settings, value);
                }
            }
        );
        repeat_while_held(button, step);
    }
    row
}

/// A row with a slider and the value, e.g. "30 %". Moves in `scale.step` steps.
pub fn slider_row(
    settings: &gio::Settings,
    key: Key,
    scale: Scale,
    title: &str,
    subtitle: &str,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let slider = gtk::Scale::with_range(
        gtk::Orientation::Horizontal,
        scale.min,
        scale.max,
        scale.step,
    );
    slider.set_draw_value(false);
    // A fixed width, so the sliders of a group line up.
    slider.set_width_request(200);
    slider.set_valign(gtk::Align::Center);
    slider.update_property(&[gtk::accessible::Property::Label(title)]);
    let label = gtk::Label::builder()
        .css_classes(["numeric"])
        .width_chars(5)
        .xalign(1.0)
        .build();
    row.add_suffix(&slider);
    row.add_suffix(&label);

    let update = glib::clone!(
        #[weak]
        slider,
        #[weak]
        label,
        move |s: &gio::Settings| {
            let value = key.get(s);
            label.set_label(&scale.format(value));
            if (slider.value() - value).abs() > scale.step / 1000.0 {
                slider.set_value(value);
            }
        }
    );
    update(settings);
    settings.connect_changed(Some(key.name()), move |s, _| update(s));

    slider.connect_value_changed(glib::clone!(
        #[strong]
        settings,
        move |slider| {
            let snapped = scale.snapped(slider.value());
            if (key.get(&settings) - snapped).abs() > scale.step / 1000.0 {
                key.set(&settings, snapped);
            }
        }
    ));
    row
}

/// Holding the button repeats `step`: after REPEAT_DELAY, every REPEAT_EVERY.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(80);

/// Pointer presses are handled here (step on press, repeat while held); keyboard
/// activation through the button's `activate` signal.
pub fn repeat_while_held(button: &gtk::Button, step: impl Fn() + Clone + 'static) {
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let stop = glib::clone!(
        #[strong]
        timer,
        #[weak]
        button,
        move || {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            button.unset_state_flags(gtk::StateFlags::ACTIVE);
        }
    );

    let gesture = gtk::GestureClick::new();
    // Before the button's own gesture, and claimed: so no extra step on release.
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    gesture.connect_pressed(glib::clone!(
        #[strong]
        timer,
        #[strong]
        stop,
        #[strong]
        step,
        #[weak]
        button,
        move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            stop();
            button.set_state_flags(gtk::StateFlags::ACTIVE, false);
            step();
            let repeat = glib::clone!(
                #[strong]
                timer,
                #[strong]
                step,
                #[weak]
                button,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if !button.is_sensitive() {
                        // At the limit: the release may never reach an insensitive button.
                        timer.borrow_mut().take();
                        button.unset_state_flags(gtk::StateFlags::ACTIVE);
                        return glib::ControlFlow::Break;
                    }
                    step();
                    glib::ControlFlow::Continue
                }
            );
            let id = glib::timeout_add_local_once(
                REPEAT_DELAY,
                glib::clone!(
                    #[strong]
                    timer,
                    move || {
                        timer.replace(Some(glib::timeout_add_local(REPEAT_EVERY, repeat)));
                    }
                ),
            );
            timer.replace(Some(id));
        }
    ));
    gesture.connect_released({
        let stop = stop.clone();
        move |_, _, _, _| stop()
    });
    gesture.connect_cancel(move |_, _| stop());
    button.add_controller(gesture);

    // Keyboard (Space, Enter). Not `clicked`: that also fires after a pointer press.
    button.connect_activate(move |_| step());
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAG: Scale = Scale {
        min: 1.25,
        max: 4.0,
        step: 0.25,
        digits: 2,
        unit: "×",
    };

    #[test]
    fn steps_on_the_grid_within_the_range() {
        assert_eq!(MAG.stepped(1.5, true), 1.75);
        assert_eq!(MAG.stepped(1.5, false), 1.25);
        assert_eq!(MAG.stepped(1.25, false), 1.25, "clamped at the minimum");
        assert_eq!(MAG.stepped(4.0, true), 4.0, "clamped at the maximum");
        assert_eq!(MAG.next(4.0, true), None, "no step past the maximum");
        assert_eq!(MAG.next(4.0, false), Some(3.75));
        assert_eq!(
            MAG.stepped(1.6, true),
            1.75,
            "off-grid values snap to the grid"
        );
    }

    #[test]
    fn snaps_to_the_grid() {
        assert_eq!(MAG.snapped(1.6), 1.5);
        assert_eq!(MAG.snapped(1.65), 1.75);
        assert_eq!(MAG.snapped(9.0), 4.0);
    }

    #[test]
    fn formats_with_digits_and_unit() {
        assert_eq!(MAG.format(1.5), "1.50×");
        let pct = Scale {
            min: 0.0,
            max: 100.0,
            step: 5.0,
            digits: 0,
            unit: " %",
        };
        assert_eq!(pct.format(60.0), "60 %");
    }
}
