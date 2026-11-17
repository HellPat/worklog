//! GUI termination is deferred until capture workers and persistence have drained.
unsafe extern "C" {
    fn worklog_install_signals() -> i32;
    fn worklog_should_shutdown() -> i32;
}
#[cfg(not(test))]
unsafe extern "C" {
    fn worklog_install_quit_guard() -> i32;
    fn worklog_take_quit_request() -> i32;
    fn worklog_allow_exit();
}
#[cfg(test)]
#[path = "../tests/support/canned_quit.rs"]
mod canned;
#[cfg(test)]
pub(crate) use canned::with_install_result;
#[cfg(test)]
pub(crate) use canned::{exit_allowed, request_quit};
#[cfg(test)]
use canned::{worklog_allow_exit, worklog_install_quit_guard, worklog_take_quit_request};

pub fn install_signals() -> anyhow::Result<()> {
    anyhow::ensure!(
        unsafe { worklog_install_signals() } == 0,
        "Could not install termination handlers"
    );
    Ok(())
}

/// Must be called on the main thread after GPUI installs its application delegate.
pub fn install_quit_guard() -> anyhow::Result<()> {
    anyhow::ensure!(
        unsafe { worklog_install_quit_guard() } == 0,
        "Could not defer application termination"
    );
    Ok(())
}

pub fn requested() -> bool {
    unsafe { worklog_should_shutdown() != 0 }
}

/// UI Quit is cancellable; SIGTERM/SIGINT still drain without interaction.
pub fn take_quit_request() -> bool {
    unsafe { worklog_take_quit_request() != 0 }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    #[default]
    Running,
    Confirming,
    Finishing,
    Farewell(std::time::Instant),
}
impl State {
    pub fn request(&mut self) -> bool {
        if *self != Self::Running {
            return false;
        }
        *self = Self::Confirming;
        true
    }
    pub fn cancel(&mut self) {
        if *self == Self::Confirming {
            *self = Self::Running;
        }
    }
    pub fn finish(&mut self) -> bool {
        if self.is_finishing() {
            return false;
        }
        *self = Self::Finishing;
        true
    }
    pub fn farewell(&mut self, now: std::time::Instant) -> bool {
        if *self == Self::Finishing {
            *self = Self::Farewell(now);
            true
        } else {
            false
        }
    }
    pub fn is_farewell(self) -> bool {
        matches!(self, Self::Farewell(_))
    }
    pub fn farewell_done(self, now: std::time::Instant) -> bool {
        matches!(self,Self::Farewell(started) if now.saturating_duration_since(started)>=std::time::Duration::from_millis(1200))
    }
    pub fn is_finishing(self) -> bool {
        matches!(self, Self::Finishing | Self::Farewell(_))
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    #[test]
    fn close_needs_confirmation_and_cancel_keeps_running() {
        let mut state = State::default();
        assert!(state.request());
        assert!(!state.is_finishing());
        assert!(!state.request());
        state.cancel();
        assert_eq!(state, State::Running);
        assert!(state.request());
        assert!(state.finish());
        state.cancel();
        assert!(state.is_finishing());
        assert!(!state.request());
        assert!(!state.finish());
    }
    #[test]
    fn termination_signal_can_drain_without_interactive_confirmation() {
        let mut state = State::Running;
        assert!(state.finish());
        assert!(state.is_finishing());
    }
}

/// Main thread only, after the final event has been stored.
pub fn allow_exit() {
    unsafe { worklog_allow_exit() }
}

#[cfg(test)]
mod farewell_contracts {
    use super::State;
    use std::time::{Duration, Instant};
    #[test]
    fn farewell_only_follows_drain_and_remains_visible_for_twelve_hundred_milliseconds() {
        let now = Instant::now();
        let mut s = State::Running;
        assert!(!s.farewell(now));
        assert!(!s.is_farewell());
        assert!(!s.farewell_done(now));
        s.request();
        assert!(!s.farewell(now));
        s.finish();
        assert!(s.farewell(now));
        assert!(s.is_farewell());
        assert!(s.is_finishing());
        assert!(!s.farewell(now + Duration::from_secs(1)));
        assert!(!s.farewell_done(now - Duration::from_secs(1)));
        assert!(!s.farewell_done(now + Duration::from_millis(1199)));
        assert!(s.farewell_done(now + Duration::from_millis(1200)));
        assert!(!s.finish());
        s.cancel();
        assert!(s.is_farewell());
    }
}
