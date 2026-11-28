//! The Timer tab (docs/ARCHITECTURE.md §9): a live status (clock, timeline, Arm / Cancel /
//! Stop), the presentation's duration and end signal, vibration reminders added and
//! removed freely, and when the timer starts. pointeurd runs the timer; this edits the
//! settings and shows its state.

// SPDX-License-Identifier: Apache-2.0

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use adw::prelude::*;
use adw::{gio, glib};

use crate::daemon::Daemon;
use crate::stepper::{Key, Scale, repeat_while_held, slider_row, stepper_row_with};
use pointeur_dbus::i18n::{fill, gettext, n_};

const REMINDERS_KEY: &str = "timer-reminders";
const DURATION_KEY: &str = "timer-duration";
const END_KEY: &str = "timer-end-signal";
const MAX_REMINDERS: usize = 10;
const MIN_DURATION: u32 = 2;
const MAX_DURATION: u32 = 180;
/// Vibration patterns: (settings value, label).
const PATTERNS: [(&str, &str); 4] = [
    ("1", n_("1 pulse")),
    ("2", n_("2 pulses")),
    ("3", n_("3 pulses")),
    ("long", n_("Long buzz")),
];
const TRIGGERS: [(&str, &str); 3] = [
    ("either", n_("Top Button or Next")),
    ("pointer", n_("Top Button")),
    ("next", n_("Next")),
];
/// How often the status follows pointeurd.
const STATUS_EVERY: Duration = Duration::from_millis(500);
/// Wait this long after the last change of a reminder's time before putting the list
/// back in time order, so a row doesn't change under the pointer while it's edited.
const RESORT_AFTER: Duration = Duration::from_millis(1000);

/// One `timer-reminders` entry: (minutes from the start, pattern).
type Reminder = (u32, String);

fn reminders(s: &gio::Settings) -> Vec<Reminder> {
    s.value(REMINDERS_KEY).get().unwrap_or_default()
}

fn save_reminders(s: &gio::Settings, list: &[Reminder]) {
    if let Err(e) = s.set_value(REMINDERS_KEY, &list.to_vec().to_variant()) {
        glib::g_warning!("pointeur-prefs", "can't save the reminders: {e}");
    }
}

fn duration(s: &gio::Settings) -> u32 {
    u32::try_from(s.int(DURATION_KEY)).unwrap_or(30)
}

// Minute rules (pure, tested) ------------------------------------------------------------

/// The nearest minute above or below reminder `i`'s that no other reminder uses, within
/// 1..duration (reminders stay inside the presentation). `None` if there is none.
fn free_time(list: &[Reminder], i: usize, up: bool, duration: u32) -> Option<u32> {
    let taken = |m: u32| list.iter().enumerate().any(|(j, r)| j != i && r.0 == m);
    let last = duration.saturating_sub(1);
    let from = list.get(i)?.0;
    let mut candidates: Box<dyn Iterator<Item = u32>> = if up {
        Box::new(from.saturating_add(1)..=last)
    } else {
        Box::new((1..from.min(last + 1)).rev())
    };
    candidates.find(|&m| !taken(m))
}

/// Where "Add" puts a new reminder: the latest free minute before the end.
fn new_reminder_time(list: &[Reminder], duration: u32) -> Option<u32> {
    (1..duration)
        .rev()
        .find(|m| !list.iter().any(|r| r.0 == *m))
}

/// The shortest duration the reminders allow: past the last one.
fn duration_floor(list: &[Reminder]) -> u32 {
    list.iter()
        .map(|r| r.0 + 1)
        .max()
        .unwrap_or(0)
        .max(MIN_DURATION)
}

fn in_time_order(list: &[Reminder]) -> bool {
    list.windows(2).all(|w| w[0].0 <= w[1].0)
}

fn pattern_index(id: &str) -> u32 {
    PATTERNS.iter().position(|(p, _)| *p == id).unwrap_or(0) as u32
}

/// "20 min"
fn minutes_label(minutes: u32) -> String {
    fill(
        // Translators: a time in minutes, e.g. "20 min".
        &gettext("{minutes} min"),
        &[("minutes", &minutes.to_string())],
    )
}

/// "12:34"
fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

// The page ----------------------------------------------------------------------------------

pub fn page(settings: &gio::Settings, daemon: &Daemon) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&status_group(settings, daemon));
    page.add(&presentation_group(settings, daemon));
    page.add(&reminders_group(settings, daemon));
    page.add(&options_group(settings));
    page
}

/// The timer's state from pointeurd, as the status shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shown {
    /// pointeurd isn't running.
    Unknown,
    Ready,
    Armed,
    /// Elapsed.
    Running(Duration),
    /// Past the duration by.
    Overtime(Duration),
}

fn shown(daemon: &Daemon, duration: Duration) -> Shown {
    let Some(state) = daemon.property::<String>("TimerState") else {
        return Shown::Unknown;
    };
    let started = daemon.property::<u64>("TimerStarted").unwrap_or(0);
    let elapsed = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|now| now.saturating_sub(Duration::from_micros(started)))
        .unwrap_or_default();
    match state.as_str() {
        "armed" => Shown::Armed,
        "running" => Shown::Running(elapsed.min(duration)),
        "overtime" => Shown::Overtime(elapsed.saturating_sub(duration)),
        _ => Shown::Ready,
    }
}

/// What the status shows: (clock, line, button label, the button is "Arm Timer", how
/// much of the timeline is filled). Outside the widget code's `clone!` blocks: xgettext
/// doesn't look into macros, so strings there aren't extracted for translation.
fn status_texts(now: Shown, total: Duration) -> (String, String, String, bool, f64) {
    match now {
        Shown::Unknown => (
            clock(total),
            gettext("Pointeur isn't running"),
            gettext("Arm Timer"),
            true,
            0.0,
        ),
        Shown::Ready => (
            clock(total),
            gettext("Ready for presentation"),
            gettext("Arm Timer"),
            true,
            0.0,
        ),
        Shown::Armed => (
            clock(total),
            gettext("Armed: starts at your first press"),
            gettext("Cancel"),
            false,
            0.0,
        ),
        Shown::Running(elapsed) => (
            clock(elapsed),
            fill(
                // Translators: time left, e.g. "7:26 left".
                &gettext("{time} left"),
                &[("time", &clock(total.saturating_sub(elapsed)))],
            ),
            gettext("Stop"),
            false,
            elapsed.as_secs_f64() / total.as_secs_f64().max(1.0),
        ),
        Shown::Overtime(over) => (
            format!("+{}", clock(over)),
            gettext("Overtime"),
            gettext("Stop"),
            false,
            1.0,
        ),
    }
}

/// Clock, status line, timeline and the one button that fits the state.
fn status_group(settings: &gio::Settings, daemon: &Daemon) -> adw::PreferencesGroup {
    let clock_label = gtk::Label::builder()
        .css_classes(["title-1", "numeric"])
        .build();
    let status = gtk::Label::builder().css_classes(["dim-label"]).build();
    let progress = Rc::new(Cell::new(0.0_f64));
    let (timeline, timeline_area) = timeline(settings, &progress);
    let button = gtk::Button::builder()
        .css_classes(["pill"])
        .halign(gtk::Align::Center)
        .margin_top(6)
        .build();
    let hint = gtk::Label::builder()
        .label(gettext(
            "Closes this window. The timer starts at your first press.",
        ))
        .css_classes(["dim-label", "caption"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    for w in [
        clock_label.upcast_ref::<gtk::Widget>(),
        status.upcast_ref(),
        timeline.upcast_ref(),
        button.upcast_ref(),
        hint.upcast_ref(),
    ] {
        content.append(w);
    }
    let group = adw::PreferencesGroup::new();
    group.add(&content);

    let current = Rc::new(Cell::new(Shown::Unknown));
    let refresh = glib::clone!(
        #[strong]
        settings,
        #[strong]
        daemon,
        #[strong]
        current,
        #[strong]
        progress,
        #[weak]
        clock_label,
        #[weak]
        status,
        #[weak]
        timeline_area,
        #[weak]
        button,
        #[weak]
        hint,
        move || {
            let total = Duration::from_secs(u64::from(duration(&settings)) * 60);
            let now = shown(&daemon, total);
            current.set(now);
            let (clock_text, line, label, suggested, p) = status_texts(now, total);
            clock_label.set_label(&clock_text);
            status.set_label(&line);
            button.set_label(&label);
            button.set_sensitive(now != Shown::Unknown);
            if suggested {
                button.add_css_class("suggested-action");
            } else {
                button.remove_css_class("suggested-action");
            }
            hint.set_visible(suggested);
            if (progress.get() - p).abs() > f64::EPSILON {
                progress.set(p);
                // The drawing itself: redrawing its box doesn't repaint it.
                timeline_area.queue_draw();
            }
        }
    );
    refresh();
    settings.connect_changed(None, {
        let refresh = refresh.clone();
        move |_, _| refresh()
    });
    glib::timeout_add_local(STATUS_EVERY, {
        let group = group.downgrade();
        move || {
            if group.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            refresh();
            glib::ControlFlow::Continue
        }
    });

    let failed = gettext("Couldn't Change the Timer");
    button.connect_clicked(glib::clone!(
        #[strong]
        daemon,
        #[strong]
        current,
        #[strong]
        failed,
        move |button| {
            let arm = matches!(current.get(), Shown::Ready);
            let button = button.downgrade();
            let failed = failed.clone();
            let method = if arm { "StartTimer" } else { "StopTimer" };
            daemon.call(method, None, move |result| {
                let Some(button) = button.upgrade() else {
                    return;
                };
                let Some(window) = button.root().and_downcast::<gtk::Window>() else {
                    return;
                };
                match result {
                    // Armed: back to the slides.
                    Ok(()) if arm => window.close(),
                    Ok(()) => {}
                    Err(e) => alert(&window, &failed, &e),
                }
            });
        }
    ));
    group
}

/// 0 … duration, with a dot per reminder, the end signal at the end, and the time
/// passed filled in. `progress`: 0..1. Returns the whole (with its labels) and the
/// drawing, to redraw when the progress changes.
fn timeline(settings: &gio::Settings, progress: &Rc<Cell<f64>>) -> (gtk::Box, gtk::DrawingArea) {
    let area = gtk::DrawingArea::builder()
        .content_height(28)
        .hexpand(true)
        .build();
    area.set_draw_func(glib::clone!(
        #[strong]
        settings,
        #[strong]
        progress,
        move |area, cr, w, h| {
            let total = f64::from(duration(&settings).max(1));
            let fg = area.color();
            let accent = adw::StyleManager::default().accent_color_rgba();
            let (pad, y) = (10.0, f64::from(h) / 2.0);
            let (x0, x1) = (pad, f64::from(w) - pad);
            let x_at = |m: f64| x0 + (x1 - x0) * (m / total).clamp(0.0, 1.0);
            let set = |c: &gtk::gdk::RGBA, alpha: f32| {
                cr.set_source_rgba(
                    f64::from(c.red()),
                    f64::from(c.green()),
                    f64::from(c.blue()),
                    f64::from(c.alpha() * alpha),
                );
            };
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_line_width(4.0);
            set(&fg, 0.15);
            cr.move_to(x0, y);
            cr.line_to(x1, y);
            let _ = cr.stroke();
            let p = progress.get();
            if p > 0.0 {
                set(&accent, 1.0);
                cr.move_to(x0, y);
                cr.line_to(x0 + (x1 - x0) * p, y);
                let _ = cr.stroke();
            }
            let dot = |x: f64, r: f64, passed: bool| {
                if passed {
                    set(&accent, 1.0);
                } else {
                    set(&fg, 0.55);
                }
                cr.arc(x, y, r, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            };
            for (m, _) in reminders(&settings) {
                let m = f64::from(m);
                if m < total {
                    dot(x_at(m), 5.0, m / total <= p);
                }
            }
            if settings.boolean(END_KEY) {
                dot(x1, 7.0, p >= 1.0);
            }
        }
    ));
    let start = gtk::Label::builder()
        .label(minutes_label(0))
        .css_classes(["dim-label", "caption"])
        .hexpand(true)
        .xalign(0.0)
        .build();
    let end = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .xalign(1.0)
        .build();
    let update_end = glib::clone!(
        #[weak]
        end,
        #[weak]
        area,
        move |s: &gio::Settings| {
            end.set_label(&minutes_label(duration(s)));
            area.queue_draw();
        }
    );
    update_end(settings);
    settings.connect_changed(None, move |s, _| update_end(s));
    let labels = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    labels.append(&start);
    labels.append(&end);
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(12)
        .build();
    column.append(&area);
    column.append(&labels);
    (column, area)
}

/// Duration and the end signal.
fn presentation_group(settings: &gio::Settings, daemon: &Daemon) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Presentation"))
        .build();
    group.add(&stepper_row_with(
        settings,
        "",
        |s| f64::from(duration(s)),
        |s, v| {
            let _ = s.set_int(DURATION_KEY, v.round() as i32);
        },
        |s, v, up| {
            let v = v.round() as u32;
            let next = if up { v + 1 } else { v.saturating_sub(1) };
            (duration_floor(&reminders(s))..=MAX_DURATION)
                .contains(&next)
                .then_some(f64::from(next))
        },
        Scale {
            min: f64::from(MIN_DURATION),
            max: f64::from(MAX_DURATION),
            step: 1.0,
            digits: 0,
            unit: n_(" min"),
        },
        &gettext("Duration"),
        &gettext("After it, the timer counts overtime, silently"),
    ));
    let end = adw::SwitchRow::builder()
        .title(gettext("End Signal"))
        .subtitle(gettext("Two long buzzes when the time is up"))
        .build();
    settings.bind(END_KEY, &end, "active").build();
    end.add_suffix(&test_button(daemon, || "end".to_owned()));
    group.add(&end);
    group
}

/// A row's widgets; rows edit the reminder at their index.
struct ReminderRow {
    row: adw::ActionRow,
    minus: gtk::Button,
    plus: gtk::Button,
    pattern: gtk::DropDown,
}

/// The reminders, in time order; "+ Add" in the header.
fn reminders_group(settings: &gio::Settings, daemon: &Daemon) -> adw::PreferencesGroup {
    let add = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("list-add-symbolic")
                .label(gettext("Add"))
                .build(),
        )
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Vibration Reminders"))
        .description(gettext("Counted from your first press"))
        .header_suffix(&add)
        .build();
    let empty = adw::ActionRow::builder()
        .title(gettext("No reminders"))
        .css_classes(["dim-label"])
        .build();
    group.add(&empty);

    let rows: Rc<RefCell<Vec<ReminderRow>>> = Rc::default();
    let updating = Rc::new(Cell::new(false));
    let resort: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();

    let sync = glib::clone!(
        #[weak]
        group,
        #[weak]
        empty,
        #[weak]
        add,
        #[strong]
        rows,
        #[strong]
        updating,
        #[strong]
        resort,
        #[strong]
        daemon,
        move |s: &gio::Settings| {
            let list = reminders(s);
            let total = duration(s);
            // As many rows as reminders.
            let mut r = rows.borrow_mut();
            while r.len() > list.len() {
                if let Some(old) = r.pop() {
                    group.remove(&old.row);
                }
            }
            while r.len() < list.len() {
                let new = reminder_row(s, &daemon, r.len(), &updating);
                group.add(&new.row);
                r.push(new);
            }
            updating.set(true);
            for (i, (row, (minutes, pattern))) in r.iter().zip(&list).enumerate() {
                row.row.set_title(&minutes_label(*minutes));
                row.minus
                    .set_sensitive(free_time(&list, i, false, total).is_some());
                row.plus
                    .set_sensitive(free_time(&list, i, true, total).is_some());
                row.pattern.set_selected(pattern_index(pattern));
            }
            updating.set(false);
            empty.set_visible(list.is_empty());
            add.set_sensitive(
                list.len() < MAX_REMINDERS && new_reminder_time(&list, total).is_some(),
            );
            // Back in time order, a moment after the last change.
            if let Some(id) = resort.borrow_mut().take() {
                id.remove();
            }
            if !in_time_order(&list) {
                let id = glib::timeout_add_local_once(
                    RESORT_AFTER,
                    glib::clone!(
                        #[strong]
                        s,
                        #[strong]
                        resort,
                        move || {
                            resort.borrow_mut().take();
                            let mut list = reminders(&s);
                            list.sort_by_key(|r| r.0);
                            save_reminders(&s, &list);
                        }
                    ),
                );
                resort.replace(Some(id));
            }
        }
    );
    sync(settings);
    settings.connect_changed(None, move |s, _| sync(s));

    add.connect_clicked(glib::clone!(
        #[strong]
        settings,
        move |_| {
            let mut list = reminders(&settings);
            if let Some(m) = new_reminder_time(&list, duration(&settings)) {
                list.push((m, "1".to_owned()));
                list.sort_by_key(|r| r.0);
                save_reminders(&settings, &list);
            }
        }
    ));
    group
}

/// `20 min  − +  [1 pulse ▾]  ▶  ✕`, editing reminder `i`.
fn reminder_row(
    settings: &gio::Settings,
    daemon: &Daemon,
    i: usize,
    updating: &Rc<Cell<bool>>,
) -> ReminderRow {
    let row = adw::ActionRow::new();
    let button = |icon: &str, tooltip: &str| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .build()
    };
    let minus = button("list-remove-symbolic", &gettext("Earlier"));
    let plus = button("list-add-symbolic", &gettext("Later"));
    let labels: Vec<String> = PATTERNS.iter().map(|(_, l)| gettext(*l)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let pattern = gtk::DropDown::from_strings(&labels);
    pattern.set_valign(gtk::Align::Center);
    // One width for all, so the rows' buttons line up.
    pattern.set_width_request(132);
    let remove = button("window-close-symbolic", &gettext("Remove"));
    row.add_suffix(&minus);
    row.add_suffix(&plus);
    row.add_suffix(&pattern);
    row.add_suffix(&test_button(
        daemon,
        glib::clone!(
            #[weak]
            pattern,
            #[upgrade_or]
            "1".to_owned(),
            move || PATTERNS[pattern.selected() as usize % PATTERNS.len()]
                .0
                .to_owned()
        ),
    ));
    row.add_suffix(&remove);

    for (button, up) in [(&minus, false), (&plus, true)] {
        repeat_while_held(
            button,
            glib::clone!(
                #[strong]
                settings,
                move || {
                    let mut list = reminders(&settings);
                    if let Some(m) = free_time(&list, i, up, duration(&settings)) {
                        list[i].0 = m;
                        save_reminders(&settings, &list);
                    }
                }
            ),
        );
    }
    pattern.connect_selected_notify(glib::clone!(
        #[strong]
        settings,
        #[strong]
        updating,
        move |dd| {
            if updating.get() {
                return;
            }
            let mut list = reminders(&settings);
            if let (Some(r), Some((id, _))) =
                (list.get_mut(i), PATTERNS.get(dd.selected() as usize))
            {
                (*id).clone_into(&mut r.1);
                save_reminders(&settings, &list);
            }
        }
    ));
    remove.connect_clicked(glib::clone!(
        #[strong]
        settings,
        move |_| {
            let mut list = reminders(&settings);
            if i < list.len() {
                list.remove(i);
                save_reminders(&settings, &list);
            }
        }
    ));
    ReminderRow {
        row,
        minus,
        plus,
        pattern,
    }
}

/// ▶: plays a pattern on the presenter.
fn test_button(daemon: &Daemon, pattern: impl Fn() -> String + 'static) -> gtk::Button {
    let test = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .tooltip_text(gettext(
            "Try this vibration (wake the presenter first: press any button)",
        ))
        .css_classes(["flat", "circular"])
        .valign(gtk::Align::Center)
        .build();
    let failed = gettext("Couldn't Vibrate");
    test.connect_clicked(glib::clone!(
        #[strong]
        daemon,
        #[strong]
        failed,
        move |test| {
            let test = test.downgrade();
            let failed = failed.clone();
            daemon.call(
                "TestVibration",
                Some(&(pattern(),).to_variant()),
                move |result| {
                    if let (Err(e), Some(test)) = (result, test.upgrade()) {
                        alert(&test, &failed, &e);
                    }
                },
            );
        }
    ));
    test
}

fn options_group(settings: &gio::Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Options"))
        .build();
    group.add(&trigger_row(settings));
    group.add(&slider_row(
        settings,
        Key::Int("timer-strength"),
        Scale {
            min: 10.0,
            max: 100.0,
            step: 10.0,
            digits: 0,
            unit: n_(" %"),
        },
        &gettext("Vibration Strength"),
        &gettext("Strong vibrations can be heard in a quiet room"),
    ));
    group
}

fn trigger_row(settings: &gio::Settings) -> adw::ComboRow {
    let labels: Vec<String> = TRIGGERS.iter().map(|(_, l)| gettext(*l)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(gettext("Start Timer On"))
        // The choice shown under the title, with the row's full width: next to it,
        // longer translations were cut off ("Верхняя кнопка или «В…").
        .use_subtitle(true)
        .model(&gtk::StringList::new(&labels))
        .build();
    settings
        .bind("timer-trigger", &row, "selected")
        .mapping(|v, _| {
            let id: String = v.get()?;
            let i = TRIGGERS.iter().position(|(t, _)| *t == id).unwrap_or(0) as u32;
            Some(i.to_value())
        })
        .set_mapping(|v, _| {
            let i: u32 = v.get().ok()?;
            TRIGGERS.get(i as usize).map(|(t, _)| t.to_variant())
        })
        .build();
    row
}

/// Shows a D-Bus error from pointeurd, without the D-Bus error name prefix.
fn alert(widget: &impl IsA<gtk::Widget>, heading: &str, e: &glib::Error) {
    let mut e = e.clone();
    if gio::DBusError::is_remote_error(&e) {
        gio::DBusError::strip_remote_error(&mut e);
    }
    let text = e.message().to_owned();
    let dialog = adw::AlertDialog::new(Some(heading), Some(&text));
    dialog.add_response("ok", &gettext("OK"));
    dialog.present(Some(widget));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(minutes: &[u32]) -> Vec<Reminder> {
        minutes.iter().map(|&m| (m, "1".to_owned())).collect()
    }

    #[test]
    fn steps_skip_taken_minutes_and_stay_inside_the_duration() {
        // Another at 1 min: 3 goes down to 2, then no further.
        assert_eq!(free_time(&list(&[1, 3]), 1, false, 30), Some(2));
        assert_eq!(free_time(&list(&[1, 2]), 1, false, 30), None);
        // Another at 2 min: 3 jumps to 1, and 1 jumps up to 3.
        assert_eq!(free_time(&list(&[2, 3]), 1, false, 30), Some(1));
        assert_eq!(free_time(&list(&[2, 1]), 1, true, 30), Some(3));
        // The end: a reminder stops a minute before the duration.
        assert_eq!(free_time(&list(&[28]), 0, true, 30), Some(29));
        assert_eq!(free_time(&list(&[29]), 0, true, 30), None);
        assert_eq!(free_time(&list(&[28, 29]), 0, true, 30), None);
    }

    #[test]
    fn add_takes_the_latest_free_minute() {
        assert_eq!(new_reminder_time(&list(&[20, 25]), 30), Some(29));
        assert_eq!(new_reminder_time(&list(&[29, 28]), 30), Some(27));
        assert_eq!(new_reminder_time(&list(&[1]), 2), None);
    }

    #[test]
    fn the_duration_stays_past_the_last_reminder() {
        assert_eq!(duration_floor(&list(&[20, 28, 25])), 29);
        assert_eq!(duration_floor(&[]), MIN_DURATION);
    }

    #[test]
    fn formats_clocks() {
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
        assert_eq!(clock(Duration::from_secs(1800)), "30:00");
    }

    #[test]
    fn default_reminders_are_valid() {
        let schema = include_str!("../../../data/net.sevenportals.Pointeur.gschema.xml");
        let default_of = |key: &str| {
            let rest = &schema[schema.find(&format!("name=\"{key}\"")).unwrap()..];
            rest[rest.find("<default>").unwrap() + 9..rest.find("</default>").unwrap()].to_owned()
        };
        let reminders: Vec<Reminder> = glib::Variant::parse(
            Some(glib::VariantTy::new("a(us)").unwrap()),
            &default_of(REMINDERS_KEY),
        )
        .unwrap()
        .get()
        .unwrap();
        let duration: u32 = default_of(DURATION_KEY).parse().unwrap();
        assert!(in_time_order(&reminders));
        assert!(
            duration_floor(&reminders) <= duration,
            "inside the duration"
        );
        let mut times: Vec<u32> = reminders.iter().map(|r| r.0).collect();
        times.dedup();
        assert_eq!(times.len(), reminders.len(), "no shared minutes");
        for (_, pattern) in &reminders {
            assert!(PATTERNS.iter().any(|(p, _)| p == pattern), "{pattern}");
        }
    }
}
