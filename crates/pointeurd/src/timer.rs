//! The presentation timer (docs/ARCHITECTURE.md §4), as pure logic: armed, it
//! starts at the first press of the chosen kind, reports each vibration as it falls
//! due, and after the presentation's duration counts on as overtime (silently) until
//! stopped. The daemon owns the clock, the presses and the vibrating.

// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, SystemTime};

use pointeur_dbus::i18n::{fill, gettext, ngettext};
use pointeur_device::hidpp::Pattern;
use tokio::time::Instant;

/// What starts an armed timer (`timer-trigger`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Either,
    Pointer,
    Next,
}

impl Trigger {
    pub fn parse(name: &str) -> Self {
        match name {
            "pointer" => Self::Pointer,
            "next" => Self::Next,
            _ => Self::Either,
        }
    }

    fn accepts(self, start: Start) -> bool {
        matches!(
            (self, start),
            (Self::Either, _) | (Self::Pointer, Start::Pointer) | (Self::Next, Start::Next)
        )
    }
}

/// A press that can start the timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The top button: clicked, or held to point.
    Pointer,
    Next,
}

/// One vibration of the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub at: Duration,
    pub pattern: Pattern,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Off,
    Armed,
    Running {
        since: Instant,
        wall: SystemTime,
        /// How many steps have been played (or skipped).
        done: usize,
    },
}

#[derive(Debug)]
pub struct Timer {
    /// `timer-reminders`: (minutes, pattern).
    reminders: Vec<(u32, String)>,
    /// `timer-duration`.
    duration: Duration,
    /// `timer-end-signal`: two long buzzes at the duration.
    end_signal: bool,
    /// The reminders within the duration, then the end signal; in time order.
    plan: Vec<Step>,
    trigger: Trigger,
    state: State,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            reminders: Vec::new(),
            duration: minutes(30),
            end_signal: true,
            plan: Vec::new(),
            trigger: Trigger::Either,
            state: State::Off,
        }
    }
}

fn minutes(m: u32) -> Duration {
    Duration::from_secs(u64::from(m) * 60)
}

impl Timer {
    /// From `timer-reminders`: (minutes, pattern).
    pub fn set_reminders(&mut self, reminders: &[(u32, String)], now: Instant) {
        self.reminders = reminders.to_vec();
        self.replan(now);
    }

    /// From `timer-duration`, in minutes.
    pub fn set_duration(&mut self, minutes_: u32, now: Instant) {
        self.duration = minutes(minutes_.max(1));
        self.replan(now);
    }

    /// From `timer-end-signal`.
    pub fn set_end_signal(&mut self, on: bool, now: Instant) {
        self.end_signal = on;
        self.replan(now);
    }

    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.trigger = trigger;
    }

    /// Rebuilds the plan. While running, steps whose time has passed are skipped, not
    /// played late. Reminders at or after the duration are left out: nothing happens
    /// in overtime.
    fn replan(&mut self, now: Instant) {
        let mut plan: Vec<Step> = self
            .reminders
            .iter()
            .filter_map(|(m, pattern)| {
                Some(Step {
                    at: minutes(*m),
                    pattern: Pattern::parse(pattern)?,
                })
            })
            .filter(|s| s.at < self.duration)
            .collect();
        plan.sort_by_key(|s| s.at);
        if self.end_signal {
            plan.push(Step {
                at: self.duration,
                pattern: Pattern::End,
            });
        }
        self.plan = plan;
        if let State::Running { since, done, .. } = &mut self.state {
            let elapsed = now.saturating_duration_since(*since);
            *done = self.plan.iter().take_while(|s| s.at <= elapsed).count();
        }
    }

    /// Arms the timer (also from running: a restart at the next press).
    pub fn arm(&mut self) {
        self.state = State::Armed;
    }

    pub fn stop(&mut self) {
        self.state = State::Off;
    }

    /// A press. Returns true if it started the timer.
    pub fn press(&mut self, start: Start, now: Instant, wall: SystemTime) -> bool {
        if self.state != State::Armed || !self.trigger.accepts(start) {
            return false;
        }
        self.state = State::Running {
            since: now,
            wall,
            done: 0,
        };
        true
    }

    /// When the next step falls due.
    pub fn next_due(&self) -> Option<Instant> {
        match self.state {
            State::Running { since, done, .. } => self.plan.get(done).map(|s| since + s.at),
            _ => None,
        }
    }

    /// Marks every step due at `now` as done and returns the pattern to play: the
    /// last due one (several only if they share a time, or after a stall).
    pub fn take_due(&mut self, now: Instant) -> Option<Pattern> {
        let State::Running { since, done, .. } = &mut self.state else {
            return None;
        };
        let elapsed = now.saturating_duration_since(*since);
        let mut pattern = None;
        while let Some(step) = self.plan.get(*done).filter(|s| s.at <= elapsed) {
            pattern = Some(step.pattern);
            *done += 1;
        }
        pattern
    }

    /// Running, in time or in overtime (the clock is shown).
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    /// "off", "armed", "running" or "overtime" (the D-Bus `TimerState`).
    pub fn state_name(&self, now: Instant) -> &'static str {
        match self.state {
            State::Off => "off",
            State::Armed => "armed",
            State::Running { since, .. }
                if now.saturating_duration_since(since) >= self.duration =>
            {
                "overtime"
            }
            State::Running { .. } => "running",
        }
    }

    /// When it started (wall clock), while running.
    pub fn started(&self) -> Option<SystemTime> {
        match self.state {
            State::Running { wall, .. } => Some(wall),
            _ => None,
        }
    }

    /// "30 min, 3 reminders" (the reminders that fall within the duration).
    pub fn summary(&self) -> String {
        let n = self
            .plan
            .iter()
            .filter(|s| s.pattern != Pattern::End)
            .count();
        let reminders = if n == 0 {
            gettext("no reminders")
        } else {
            fill(
                &ngettext("{n} reminder", "{n} reminders", n as u32),
                &[("n", &n.to_string())],
            )
        };
        fill(
            // Translators: the timer's plan, e.g. "30 min, 3 reminders".
            &gettext("{minutes} min, {reminders}"),
            &[
                ("minutes", &(self.duration.as_secs() / 60).to_string()),
                ("reminders", &reminders),
            ],
        )
    }

    /// A line for the tray while running: "12:34 elapsed · 17:26 left", or
    /// "Overtime +2:15".
    pub fn describe(&self, now: Instant) -> String {
        let State::Running { since, .. } = self.state else {
            return String::new();
        };
        let elapsed = now.saturating_duration_since(since);
        let clock = |d: Duration| {
            let s = d.as_secs();
            format!("{}:{:02}", s / 60, s % 60)
        };
        if elapsed >= self.duration {
            fill(
                &gettext("Overtime +{time}"),
                &[("time", &clock(elapsed - self.duration))],
            )
        } else {
            // Seconds left round up: "0:01 left" until the end, never "0:00 left".
            let left = self.duration - elapsed;
            let left = Duration::from_secs(left.as_secs() + u64::from(left.subsec_nanos() > 0));
            fill(
                // Translators: the running timer, e.g. "12:34 elapsed · 17:26 left".
                &gettext("{elapsed} elapsed · {left} left"),
                &[("elapsed", &clock(elapsed)), ("left", &clock(left))],
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reminders(list: &[(u32, &str)]) -> Vec<(u32, String)> {
        list.iter().map(|&(m, p)| (m, p.to_owned())).collect()
    }

    fn min(m: u64) -> Duration {
        Duration::from_secs(m * 60)
    }

    fn timer(list: &[(u32, &str)], duration: u32, end: bool) -> (Timer, Instant) {
        let now = Instant::now();
        let mut t = Timer::default();
        t.set_reminders(&reminders(list), now);
        t.set_duration(duration, now);
        t.set_end_signal(end, now);
        (t, now)
    }

    #[test]
    fn starts_only_when_armed_and_on_the_chosen_press() {
        let (mut t, now) = timer(&[(20, "1")], 30, true);
        let wall = SystemTime::now();
        assert!(!t.press(Start::Pointer, now, wall), "not armed");
        t.set_trigger(Trigger::Next);
        t.arm();
        assert_eq!(t.state_name(now), "armed");
        assert!(!t.press(Start::Pointer, now, wall), "wrong button");
        assert!(t.press(Start::Next, now, wall));
        assert!(!t.press(Start::Next, now, wall), "already running");
        assert_eq!(t.state_name(now), "running");
        assert_eq!(t.started(), Some(wall));
    }

    #[test]
    fn plays_reminders_in_order_then_the_end_signal_then_overtime() {
        let (mut t, now) = timer(&[(28, "3"), (20, "1"), (25, "2")], 30, true);
        t.arm();
        t.press(Start::Pointer, now, SystemTime::now());
        assert_eq!(t.next_due(), Some(now + min(20)));
        assert_eq!(t.take_due(now + min(19)), None);
        assert_eq!(t.take_due(now + min(20)), Some(Pattern::Pulses(1)));
        assert_eq!(t.take_due(now + min(25)), Some(Pattern::Pulses(2)));
        assert_eq!(t.take_due(now + min(28)), Some(Pattern::Pulses(3)));
        assert_eq!(t.next_due(), Some(now + min(30)));
        assert_eq!(t.take_due(now + min(30)), Some(Pattern::End));
        assert_eq!(t.state_name(now + min(30)), "overtime");
        assert!(t.is_running(), "overtime keeps counting");
        assert_eq!(t.next_due(), None, "nothing happens in overtime");
        assert_eq!(
            t.describe(now + min(32) + Duration::from_secs(15)),
            "Overtime +2:15"
        );
        t.stop();
        assert_eq!(t.state_name(now + min(33)), "off");
    }

    #[test]
    fn describes_the_time_left() {
        let (mut t, now) = timer(&[], 30, false);
        t.arm();
        t.press(Start::Next, now, SystemTime::now());
        assert_eq!(
            t.describe(now + min(12) + Duration::from_secs(34)),
            "12:34 elapsed · 17:26 left"
        );
        assert_eq!(
            t.describe(now + min(30) - Duration::from_millis(400)),
            "29:59 elapsed · 0:01 left"
        );
    }

    #[test]
    fn without_end_signal_the_duration_still_starts_overtime() {
        let (mut t, now) = timer(&[(10, "1")], 15, false);
        t.arm();
        t.press(Start::Next, now, SystemTime::now());
        assert_eq!(t.take_due(now + min(10)), Some(Pattern::Pulses(1)));
        assert_eq!(t.next_due(), None);
        assert_eq!(t.state_name(now + min(14)), "running");
        assert_eq!(t.state_name(now + min(15)), "overtime");
    }

    #[test]
    fn reminders_past_the_duration_are_left_out() {
        let (t, _) = timer(&[(10, "1"), (30, "2"), (40, "long")], 30, true);
        assert_eq!(t.summary(), "30 min, 1 reminder");
        let (t, _) = timer(&[], 20, true);
        assert_eq!(t.summary(), "20 min, no reminders");
    }

    #[test]
    fn steps_at_the_same_time_play_once() {
        let (mut t, now) = timer(&[(20, "1"), (20, "long")], 30, false);
        t.arm();
        t.press(Start::Next, now, SystemTime::now());
        assert_eq!(t.take_due(now + min(20)), Some(Pattern::Long));
    }

    #[test]
    fn edits_while_running_skip_passed_steps() {
        let (mut t, now) = timer(&[(10, "1"), (25, "2")], 30, true);
        t.arm();
        t.press(Start::Next, now, SystemTime::now());
        // At 15 min, a reminder at 12 min is added: it has passed, so it's skipped.
        t.set_reminders(
            &reminders(&[(10, "1"), (12, "2"), (25, "2")]),
            now + min(15),
        );
        assert_eq!(t.next_due(), Some(now + min(25)));
        // The duration shortened to 20 min at 16 min: the end signal moves to 20.
        t.set_duration(20, now + min(16));
        assert_eq!(t.next_due(), Some(now + min(20)));
    }

    #[test]
    fn restart_rearms() {
        let (mut t, now) = timer(&[(20, "1")], 30, true);
        t.arm();
        t.press(Start::Next, now, SystemTime::now());
        t.arm();
        assert_eq!(t.state_name(now), "armed");
        assert_eq!(t.next_due(), None);
    }
}
