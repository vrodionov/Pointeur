//! The spotlight state machine.
//!
//! Pure logic with explicit timestamps, so it can be tested without devices or real
//! time. The motion rules and their timings (600 ms idle, 250 ms after a slide key)
//! are derived from Projecteur's `src/spotlight.cc` (gbin/Projecteur@5a174f6;
//! Copyright 2018-2021 Jahn Fuchs, MIT license, see THIRD_PARTY_NOTICES.md):
//!
//! - presenter motion turns the spot on and restarts an idle timer; when the timer
//!   expires, the spot turns off;
//! - on devices that leak a small movement when Next/Back is released, motion shortly
//!   after a slide key doesn't turn the spot on.
//!
//! Where the presenter reports holding its button (the Spotlight's long press, diverted
//! over HID++), that is exact instead: the spot shows from press to release, also while
//! the presenter is held still and sends no motion (it may not, over Bluetooth). Motion
//! alone keeps the idle timer as a fallback (no HID++, or before the diversion is set).
//!
//! Additionally, the spot can be forced on manually (tray, shortcut) for use without a
//! presenter. A manual spot has no idle timeout; it ends when forced off, or when the
//! presenter is used: presenter motion takes over and the spot then ends like any
//! pointing session. That way the presenter always offers a way out.

// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotConfig {
    /// How long after the last motion the spot turns off. Projecteur: 600 ms.
    pub idle_timeout: Duration,
    /// How long after a slide key motion is ignored (on leaky devices). Projecteur: 250 ms.
    pub leaked_motion_window: Duration,
    /// While the button is reported held: a safety net in case the release is never
    /// reported (connection lost mid-hold). The spot ends this long after the press or
    /// the last motion.
    pub held_timeout: Duration,
}

impl Default for SpotConfig {
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_millis(600),
            leaked_motion_window: Duration::from_millis(250),
            held_timeout: Duration::from_secs(30),
        }
    }
}

/// The spot's mode. Reported whenever it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotChange {
    /// Hidden.
    Off,
    /// Shown because the presenter is pointing; ends on its own.
    Pointing,
    /// Shown because it was switched on (tray, shortcut); stays until switched off or
    /// the presenter takes over.
    Manual,
}

impl SpotChange {
    pub fn is_on(self) -> bool {
        self != Self::Off
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Off,
    Pointing { deadline: Instant },
    Manual,
}

impl State {
    fn mode(self) -> SpotChange {
        match self {
            Self::Off => SpotChange::Off,
            Self::Pointing { .. } => SpotChange::Pointing,
            Self::Manual => SpotChange::Manual,
        }
    }
}

#[derive(Debug)]
pub struct SpotLogic {
    config: SpotConfig,
    state: State,
    last_slide_key: Option<Instant>,
    /// The presenter reports its button held (see [`Self::hold`]).
    held: bool,
}

impl SpotLogic {
    pub fn new(config: SpotConfig) -> Self {
        Self {
            config,
            state: State::Off,
            last_slide_key: None,
            held: false,
        }
    }

    pub fn mode(&self) -> SpotChange {
        self.state.mode()
    }

    pub fn is_on(&self) -> bool {
        self.mode().is_on()
    }

    /// When [`Self::tick`] should next be called, if the spot is waiting to turn off.
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            State::Pointing { deadline } => Some(deadline),
            _ => None,
        }
    }

    /// Presenter motion at `at`. `leaky` says whether this device leaks motion after
    /// slide keys (see [`crate::Model::leaks_motion_after_slide_keys`]).
    pub fn motion(&mut self, at: Instant, leaky: bool) -> Option<SpotChange> {
        let pointing = self.pointing_from(at);
        match self.state {
            State::Pointing { .. } => {
                self.state = pointing;
                None
            }
            State::Off | State::Manual => {
                if leaky && self.is_leaked(at) {
                    return None;
                }
                self.transition(pointing)
            }
        }
    }

    /// The presenter reports its pointing button pressed (`true`) or released, at `at`.
    /// Pressed: the spot shows, and stays until the release. Released: it ends now (a
    /// spot switched on by hand stays, unless the presenter had taken it over).
    pub fn hold(&mut self, at: Instant, pressed: bool) -> Option<SpotChange> {
        self.held = pressed;
        if pressed {
            return self.transition(self.pointing_from(at));
        }
        match self.state {
            State::Pointing { .. } => self.transition(State::Off),
            _ => None,
        }
    }

    fn pointing_from(&self, at: Instant) -> State {
        let timeout = if self.held {
            self.config.held_timeout
        } else {
            self.config.idle_timeout
        };
        State::Pointing {
            deadline: at + timeout,
        }
    }

    /// A slide-navigation key (press or release) at `at`.
    pub fn slide_key(&mut self, at: Instant) {
        self.last_slide_key = Some(at);
    }

    /// Advances time to `now`: turns the spot off if the idle deadline has passed.
    pub fn tick(&mut self, now: Instant) -> Option<SpotChange> {
        match self.state {
            State::Pointing { deadline } if now >= deadline => self.transition(State::Off),
            _ => None,
        }
    }

    /// Switches the spot on (manual mode, no timeout) or off.
    pub fn force(&mut self, on: bool) -> Option<SpotChange> {
        self.transition(if on { State::Manual } else { State::Off })
    }

    fn is_leaked(&self, at: Instant) -> bool {
        self.last_slide_key
            .is_some_and(|k| at.saturating_duration_since(k) < self.config.leaked_motion_window)
    }

    /// Moves to `next`, reporting the new mode if it differs from the current one.
    fn transition(&mut self, next: State) -> Option<SpotChange> {
        let changed = self.state.mode() != next.mode();
        self.state = next;
        changed.then(|| next.mode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn logic() -> (SpotLogic, Instant) {
        (SpotLogic::new(SpotConfig::default()), Instant::now())
    }

    #[test]
    fn motion_turns_spot_on_once() {
        let (mut s, t0) = logic();
        assert_eq!(s.motion(t0, true), Some(SpotChange::Pointing));
        assert_eq!(s.motion(t0 + ms(8), true), None, "already on");
        assert!(s.is_on());
    }

    #[test]
    fn spot_turns_off_after_idle_timeout_from_last_motion() {
        let (mut s, t0) = logic();
        s.motion(t0, true);
        s.motion(t0 + ms(500), true);
        assert_eq!(s.deadline(), Some(t0 + ms(1100)));
        assert_eq!(s.tick(t0 + ms(1099)), None);
        assert_eq!(s.tick(t0 + ms(1100)), Some(SpotChange::Off));
        assert!(!s.is_on());
        assert_eq!(s.deadline(), None);
    }

    #[test]
    fn motion_right_after_slide_key_is_ignored_on_leaky_devices() {
        let (mut s, t0) = logic();
        s.slide_key(t0);
        assert_eq!(s.motion(t0 + ms(100), true), None);
        assert!(!s.is_on());
        assert_eq!(
            s.motion(t0 + ms(250), true),
            Some(SpotChange::Pointing),
            "window over"
        );
    }

    #[test]
    fn motion_right_after_slide_key_counts_on_other_devices() {
        let (mut s, t0) = logic();
        s.slide_key(t0);
        assert_eq!(s.motion(t0 + ms(100), false), Some(SpotChange::Pointing));
    }

    #[test]
    fn slide_key_while_pointing_does_not_turn_spot_off() {
        let (mut s, t0) = logic();
        s.motion(t0, true);
        s.slide_key(t0 + ms(100));
        assert_eq!(s.motion(t0 + ms(150), true), None);
        assert!(s.is_on(), "suppression only applies when the spot is off");
        assert_eq!(
            s.deadline(),
            Some(t0 + ms(750)),
            "motion still extends the deadline"
        );
    }

    #[test]
    fn manual_spot_has_no_timeout() {
        let (mut s, t0) = logic();
        assert_eq!(s.force(true), Some(SpotChange::Manual));
        assert_eq!(s.deadline(), None);
        assert_eq!(s.tick(t0 + Duration::from_secs(60)), None);
        assert_eq!(s.force(false), Some(SpotChange::Off));
        assert_eq!(s.force(false), None);
    }

    #[test]
    fn presenter_motion_takes_over_a_manual_spot_and_then_ends_it() {
        let (mut s, t0) = logic();
        s.force(true);
        assert_eq!(s.motion(t0, true), Some(SpotChange::Pointing));
        assert!(s.is_on(), "still visible: no flicker");
        assert_eq!(s.tick(t0 + ms(600)), Some(SpotChange::Off));
    }

    #[test]
    fn leaked_motion_does_not_take_over_a_manual_spot() {
        let (mut s, t0) = logic();
        s.force(true);
        s.slide_key(t0);
        assert_eq!(s.motion(t0 + ms(50), true), None);
        assert_eq!(s.mode(), SpotChange::Manual);
    }

    #[test]
    fn a_held_button_keeps_the_spot_until_release() {
        let (mut s, t0) = logic();
        assert_eq!(
            s.hold(t0, true),
            Some(SpotChange::Pointing),
            "shown on press"
        );
        s.motion(t0 + ms(100), true);
        // Held still: no motion for seconds, the spot stays.
        assert_eq!(s.tick(t0 + Duration::from_secs(5)), None);
        assert!(s.is_on());
        assert_eq!(
            s.hold(t0 + Duration::from_secs(6), false),
            Some(SpotChange::Off)
        );
        assert_eq!(s.deadline(), None, "off at once on release");
        // After the release, motion alone works as before.
        assert_eq!(s.motion(t0 + ms(7000), true), Some(SpotChange::Pointing));
        assert_eq!(s.tick(t0 + ms(7600)), Some(SpotChange::Off));
    }

    #[test]
    fn a_lost_release_ends_the_hold_after_the_safety_timeout() {
        let (mut s, t0) = logic();
        s.hold(t0, true);
        s.motion(t0 + ms(1000), true);
        assert_eq!(s.tick(t0 + ms(30_999)), None);
        assert_eq!(s.tick(t0 + ms(31_000)), Some(SpotChange::Off));
    }

    #[test]
    fn a_hold_takes_over_a_manual_spot_and_its_release_ends_it() {
        let (mut s, t0) = logic();
        s.force(true);
        assert_eq!(s.hold(t0, true), Some(SpotChange::Pointing));
        assert_eq!(s.hold(t0 + ms(500), false), Some(SpotChange::Off));
    }

    #[test]
    fn a_release_leaves_a_manual_spot_alone() {
        let (mut s, t0) = logic();
        s.force(true);
        assert_eq!(s.hold(t0, false), None);
        assert_eq!(s.mode(), SpotChange::Manual);
    }

    #[test]
    fn switching_on_while_pointing_makes_it_manual() {
        let (mut s, t0) = logic();
        s.motion(t0, true);
        assert_eq!(s.force(true), Some(SpotChange::Manual));
        assert_eq!(s.tick(t0 + ms(700)), None, "manual mode has no timeout");
        assert_eq!(s.force(false), Some(SpotChange::Off));
    }
}
