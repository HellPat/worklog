//! Startup preferences and idle policy. No registration or capture during load.
#[cfg(test)]
#[path = "../tests/support/canned_idle.rs"]
mod canned_idle;
use anyhow::{Result, ensure};
#[cfg(test)]
pub(crate) use canned_idle::elapsed_timer;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub record_on_launch: bool,
    pub stop_after_minutes: Option<u64>,
}
pub const IDLE_OPTIONS: [Option<u64>; 4] = [None, Some(15), Some(30), Some(60)];
impl Options {
    pub fn load(path: &Path) -> Self {
        let mut options: Self = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if !IDLE_OPTIONS.contains(&options.stop_after_minutes) {
            options.stop_after_minutes = None;
        }
        options
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let temp = path.with_extension("startup.tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temp, path)?;
        Ok(())
    }
}
pub fn login_status() -> i32 {
    crate::platform_os::login_status()
}
pub fn set_login(enabled: bool) -> Result<()> {
    let code = crate::platform_os::set_login_item(i32::from(enabled));
    ensure!(
        code == 0,
        "macOS could not update launch at login (error {code}). Open the Worklog.app bundle and try again."
    );
    Ok(())
}
pub fn open_login_settings() {
    crate::platform_os::open_login_settings()
}
pub fn idle_seconds() -> f64 {
    crate::platform_os::idle_seconds()
}
pub struct IdleTimer {
    quiet_since: Instant,
    last_check: Instant,
}
impl Default for IdleTimer {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            quiet_since: now,
            last_check: now,
        }
    }
}
impl IdleTimer {
    pub fn reset(&mut self) {
        self.quiet_since = Instant::now();
    }
    pub fn poll(&mut self, minutes: Option<u64>, audio_active: bool) -> bool {
        self.poll_with(minutes, audio_active, idle_seconds)
    }
    fn poll_with(
        &mut self,
        minutes: Option<u64>,
        audio_active: bool,
        computer_idle: impl FnOnce() -> f64,
    ) -> bool {
        if audio_active || minutes.is_none() {
            self.reset();
        }
        if self.last_check.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.last_check = Instant::now();
        minutes.is_some_and(|minutes| {
            should_stop(
                minutes,
                computer_idle(),
                self.quiet_since.elapsed().as_secs_f64(),
            )
        })
    }
}
fn should_stop(minutes: u64, computer_idle: f64, quiet: f64) -> bool {
    let threshold = minutes.saturating_mul(60) as f64;
    computer_idle.is_finite()
        && quiet.is_finite()
        && computer_idle >= threshold
        && quiet >= threshold
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_day_is_default_and_options_persist() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("startup.json");
        let mut o = Options::load(&p);
        assert!(!o.record_on_launch);
        assert_eq!(o.stop_after_minutes, None);
        o.record_on_launch = true;
        o.stop_after_minutes = Some(30);
        o.save(&p)?;
        let o = Options::load(&p);
        assert!(o.record_on_launch);
        assert_eq!(o.stop_after_minutes, Some(30));
        Ok(())
    }
    #[test]
    fn listening_or_using_the_computer_keeps_recording() {
        assert!(!should_stop(15, 10_000., 1.));
        assert!(!should_stop(15, 1., 10_000.));
        assert!(should_stop(15, 900., 900.));
        assert!(!should_stop(15, f64::NAN, 900.));
    }
}

#[cfg(test)]
mod idle_contracts {
    use super::*;
    #[test]
    fn public_os_actions_use_the_canned_boundary_and_preserve_native_error_codes() -> Result<()> {
        use crate::platform_os::{State, with_state};
        let (result, state) = with_state(
            State {
                login_status: 2,
                idle_seconds: 901.,
                ..Default::default()
            },
            || -> Result<()> {
                assert_eq!(login_status(), 2);
                set_login(true)?;
                set_login(false)?;
                open_login_settings();
                let now = Instant::now();
                let mut timer = IdleTimer {
                    quiet_since: now - Duration::from_secs(901),
                    last_check: now - Duration::from_secs(2),
                };
                assert!(timer.poll(Some(15), false));
                Ok(())
            },
        );
        result?;
        assert_eq!(state.login_changes, [1, 0]);
        assert_eq!(state.login_settings_opened, 1);
        let (result, _) = with_state(
            State {
                login_code: -7,
                ..Default::default()
            },
            || set_login(true),
        );
        assert!(result.unwrap_err().to_string().contains("error -7"));
        Ok(())
    }
    #[test]
    fn canned_computer_idle_drives_auto_stop_and_live_speech_keeps_it_running() {
        let now = Instant::now();
        let mut timer = IdleTimer {
            quiet_since: now - Duration::from_secs(901),
            last_check: now - Duration::from_secs(2),
        };
        assert!(timer.poll_with(Some(15), false, || 901.));
        assert!(!timer.poll_with(Some(15), false, || panic!("Idle query was not throttled")));
        timer.last_check = now - Duration::from_secs(2);
        assert!(!timer.poll_with(Some(15), true, || 901.));
        assert!(timer.quiet_since.elapsed() < Duration::from_secs(1));
        timer.last_check = now - Duration::from_secs(2);
        assert!(!timer.poll_with(None, false, || panic!(
            "All-day recording should not query inactivity"
        )));
    }
    #[test]
    fn invalid_or_old_preferences_fall_back_to_all_day_and_writes_fail_cleanly() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("startup.json");
        std::fs::write(&p, r#"{"record_on_launch":true,"stop_after_minutes":1}"#)?;
        let o = Options::load(&p);
        assert!(o.record_on_launch);
        assert_eq!(o.stop_after_minutes, None);
        std::fs::write(&p, "broken")?;
        assert!(!Options::load(&p).record_on_launch);
        assert!(o.save(&d.path().join("missing/startup.json")).is_err());
        Ok(())
    }
    #[test]
    fn idle_policy_is_throttled_and_speech_resets_the_quiet_period() {
        let now = Instant::now();
        let mut timer = IdleTimer::default();
        assert!(!timer.poll(Some(15), false));
        timer.quiet_since = now - Duration::from_secs(901);
        assert!(!timer.poll(Some(15), true));
        assert!(timer.quiet_since.elapsed() < Duration::from_secs(1));
        timer.last_check = now - Duration::from_secs(2);
        assert!(!timer.poll(None, false));
        timer.last_check = now - Duration::from_secs(2);
        assert!(!timer.poll(Some(15), false));
        assert!(!should_stop(15, 900., f64::NAN));
        assert!(!should_stop(15, 899., 900.));
        assert!(!should_stop(15, 900., 899.));
        assert!(should_stop(u64::MAX, f64::MAX, f64::MAX));
    }
}

/// Last nonempty capture choice. Stopping does not erase the next start choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureChoices {
    pub audio: bool,
    pub transcript: bool,
    pub activity: bool,
}
impl Default for CaptureChoices {
    fn default() -> Self {
        Self {
            audio: true,
            transcript: true,
            activity: true,
        }
    }
}
impl CaptureChoices {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|choice| choice.any())
            .unwrap_or_default()
    }
    pub fn any(self) -> bool {
        self.audio || self.transcript || self.activity
    }
    pub fn all(self) -> bool {
        self.audio && self.transcript && self.activity
    }
    pub fn label(self) -> String {
        [
            (self.audio, "Audio"),
            (self.transcript, "Transcript"),
            (self.activity, "Activity"),
        ]
        .into_iter()
        .filter_map(|(enabled, label)| enabled.then_some(label))
        .collect::<Vec<_>>()
        .join(" + ")
    }
    pub fn save(self, path: &Path) -> Result<()> {
        ensure!(self.any(), "Choose at least one capture feature");
        let temporary = path.with_extension("capture.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&self)?)?;
        std::fs::rename(temporary, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod capture_choice_tests {
    use super::*;
    #[test]
    fn capture_choices_default_to_all_and_restore_every_nonempty_combination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("capture.json");
        assert!(CaptureChoices::load(&path).all());
        for mask in 1..8 {
            let choices = CaptureChoices {
                audio: mask & 1 != 0,
                transcript: mask & 2 != 0,
                activity: mask & 4 != 0,
            };
            choices.save(&path)?;
            assert_eq!(CaptureChoices::load(&path), choices);
        }
        std::fs::write(&path, b"invalid")?;
        assert!(CaptureChoices::load(&path).all());
        std::fs::write(
            &path,
            br#"{"audio":false,"transcript":false,"activity":false}"#,
        )?;
        assert!(CaptureChoices::load(&path).all());
        Ok(())
    }
}
