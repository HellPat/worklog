//! Permission onboarding. OS grants and actual audio checks are distinct states.
#[cfg(test)]
#[path = "../tests/unit/system_audio_probe.rs"]
mod canned_audio_contracts;
#[cfg(test)]
use crate::local_audio::canned::{Clock as DeviceTime, default_host};
use crate::time_source::TimeSource;
use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
#[cfg(not(test))]
use {crate::time_source::SystemTime as DeviceTime, cpal::default_host};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Unknown,
    NotRequested,
    Denied,
    Restricted,
    Granted,
}
impl Access {
    pub fn from_native(value: i32) -> Self {
        match value {
            0 => Self::NotRequested,
            1 => Self::Restricted,
            2 => Self::Denied,
            3 => Self::Granted,
            _ => Self::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Checking permission…",
            Self::NotRequested => "Not enabled",
            Self::Denied => "Not allowed",
            Self::Restricted => "Restricted by macOS",
            Self::Granted => "Allowed",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AudioCheck {
    #[default]
    Idle,
    Checking,
    Verified,
    NoAudio,
    Failed(String),
}
impl AudioCheck {
    pub fn label(&self) -> &str {
        match self {
            Self::Idle => "Not checked",
            Self::Checking => "Listening for system audio…",
            Self::Verified => "Audio received · verified this session",
            Self::NoAudio => "No audio received. Play sound, check the permission, then try again.",
            Self::Failed(reason) => reason,
        }
    }
}
use crate::platform_os as permission_os;
pub fn microphone_status() -> Access {
    Access::from_native(permission_os::microphone_status())
}
pub fn request_microphone() {
    // The native block owns no Rust data and returns immediately.
    permission_os::request_microphone()
}
pub fn open_privacy(pane: &str) -> Result<()> {
    // Only callers' fixed pane names are used; no shell interpolation.
    let opened = permission_os::open(&format!(
        "x-apple.systempreferences:com.apple.preference.security?{pane}"
    ))?;
    anyhow::ensure!(opened, "macOS could not open Privacy & Security");
    Ok(())
}
pub fn completed(path: &Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v["completed"] == true)
}
pub fn complete(path: &Path) -> Result<()> {
    let temp = path.with_extension("setup.tmp");
    std::fs::write(&temp, b"{\"completed\":true}")?;
    std::fs::rename(temp, path)?;
    Ok(())
}
enum Event {
    Accessibility(Result<bool, String>),
    System(u64, Result<Option<bool>, String>),
}
pub struct Permissions {
    pub microphone: Access,
    pub accessibility: Option<bool>,
    pub system_audio: AudioCheck,
    pub error: Option<String>,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    last_probe: Option<Instant>,
    probing: bool,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}
impl Default for Permissions {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            microphone: Access::Unknown,
            accessibility: None,
            system_audio: AudioCheck::Idle,
            error: None,
            tx,
            rx,
            last_probe: None,
            probing: false,
            generation: 0,
            cancel: None,
        }
    }
}
impl Permissions {
    pub fn poll(&mut self, visible: bool) -> bool {
        self.poll_with(
            visible,
            microphone_status,
            crate::activity::accessibility_status,
        )
    }
    fn poll_with(
        &mut self,
        visible: bool,
        microphone: impl FnOnce() -> Access,
        accessibility: impl FnOnce() -> Result<bool> + Send + 'static,
    ) -> bool {
        let before = (
            self.microphone,
            self.accessibility,
            self.system_audio.clone(),
            self.error.clone(),
        );
        for event in self.rx.try_iter() {
            match event {
                Event::Accessibility(result) => {
                    self.probing = false;
                    match result {
                        Ok(allowed) => {
                            self.accessibility = Some(allowed);
                            self.error = None;
                        }
                        Err(error) => {
                            self.accessibility = None;
                            self.error = Some(error);
                        }
                    }
                }
                Event::System(generation, result) => {
                    if generation != self.generation {
                        continue;
                    }
                    self.cancel = None;
                    self.system_audio = match result {
                        Ok(Some(true)) => AudioCheck::Verified,
                        Ok(Some(false)) => AudioCheck::NoAudio,
                        Ok(None) => AudioCheck::Idle,
                        Err(error) => AudioCheck::Failed(error),
                    };
                }
            }
        }
        if visible
            && self
                .last_probe
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
            && !self.probing
        {
            self.microphone = microphone();
            self.last_probe = Some(Instant::now());
            self.probing = true;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let result = accessibility().map_err(|e| e.to_string());
                let _ = tx.send(Event::Accessibility(result));
            });
        }
        before
            != (
                self.microphone,
                self.accessibility,
                self.system_audio.clone(),
                self.error.clone(),
            )
    }
    pub fn refresh(&mut self) {
        self.last_probe = None;
    }
    pub fn check_system_audio(&mut self, selected: String) {
        self.check_system_audio_with(selected, check_output);
    }
    pub(crate) fn check_system_audio_with(
        &mut self,
        selected: String,
        check: impl FnOnce(&str, &AtomicBool) -> Result<Option<bool>> + Send + 'static,
    ) {
        if matches!(self.system_audio, AudioCheck::Checking) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.system_audio = AudioCheck::Checking;
        self.generation += 1;
        let generation = self.generation;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result =
                check(&selected, &cancel).map_err(|e| format!("System audio check failed: {e}"));
            let _ = tx.send(Event::System(generation, result));
        });
    }
    pub fn cancel_check(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
            self.generation += 1;
            self.system_audio = AudioCheck::Idle;
        }
    }
    pub fn invalidate_output(&mut self) {
        self.cancel_check();
        self.system_audio = AudioCheck::Idle;
    }
}
impl Drop for Permissions {
    fn drop(&mut self) {
        self.cancel_check();
    }
}
fn has_signal(samples: impl Iterator<Item = f32>) -> bool {
    samples.filter(|s| s.is_finite()).any(|s| s.abs() > 0.0001)
}
fn check_output(selected: &str, cancel: &AtomicBool) -> Result<Option<bool>> {
    check_output_with_host(default_host(), &DeviceTime::default(), selected, cancel)
}
fn check_output_with_host(
    host: impl HostTrait,
    time: &impl TimeSource,
    selected: &str,
    cancel: &AtomicBool,
) -> Result<Option<bool>> {
    let device = if selected == crate::audio_settings::SYSTEM_DEFAULT || selected.is_empty() {
        host.default_output_device()
    } else {
        host.output_devices()?.find(|d| d.to_string() == selected)
    }
    .context("Selected output device is unavailable")?;
    let config = device.default_output_config()?;
    let signal = Arc::new(AtomicBool::new(false));
    let found = signal.clone();
    let (tx, rx) = mpsc::channel();
    let error = move |e: cpal::Error| {
        let _ = tx.send(e.to_string());
    };
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |s: &[f32], _| {
                if has_signal(s.iter().copied()) {
                    found.store(true, Ordering::Relaxed);
                }
            },
            error,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |s: &[i16], _| {
                if has_signal(s.iter().map(|s| f32::from(*s) / 32768.)) {
                    found.store(true, Ordering::Relaxed);
                }
            },
            error,
            None,
        )?,
        _ => {
            bail!("This output sample format is not supported. Choose another output in Settings.")
        }
    };
    stream.play()?;
    let deadline = time.now() + Duration::from_secs(8);
    let result = loop {
        if cancel.load(Ordering::Relaxed) {
            break None;
        }
        if let Ok(error) = rx.try_recv() {
            bail!("{error}");
        }
        if signal.load(Ordering::Relaxed) {
            break Some(true);
        }
        if time.now() >= deadline {
            break Some(false);
        }
        time.sleep(Duration::from_millis(40));
    };
    drop(stream);
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_device_checks_cannot_mark_new_devices_as_verified() {
        let mut permissions = Permissions::default();
        permissions.generation = 1;
        permissions.system_audio = AudioCheck::Checking;
        let cancelled = Arc::new(AtomicBool::new(false));
        permissions.cancel = Some(cancelled.clone());
        permissions.invalidate_output();
        assert!(cancelled.load(Ordering::Relaxed));
        // Simulate an old completion arriving after changing device.
        permissions
            .tx
            .send(Event::System(1, Ok(Some(true))))
            .unwrap();
        permissions.poll(false);
        assert_eq!(permissions.system_audio, AudioCheck::Idle);
    }
    #[test]
    fn green_checks_require_grants_or_real_audio() {
        assert_eq!(Access::from_native(0), Access::NotRequested);
        assert_eq!(Access::from_native(1), Access::Restricted);
        assert_eq!(Access::from_native(2), Access::Denied);
        assert_eq!(Access::from_native(3), Access::Granted);
        assert_eq!(Access::from_native(99), Access::Unknown);
        assert!(!has_signal([0., f32::NAN, 0.000001].into_iter()));
        assert!(has_signal([0., 0.03].into_iter()));
        let p = Permissions::default();
        assert_ne!(p.system_audio, AudioCheck::Verified);
        assert_ne!(p.microphone, Access::Granted);
        assert_ne!(p.accessibility, Some(true));
    }
    #[test]
    fn setup_completion_survives_restart_and_bad_files_repeat_setup() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("setup.json");
        assert!(!completed(&p));
        complete(&p)?;
        assert!(completed(&p));
        std::fs::write(&p, "invalid")?;
        assert!(!completed(&p));
        Ok(())
    }
}

#[cfg(test)]
mod permission_event_contracts {
    use super::*;
    #[test]
    fn current_probe_results_cover_granted_missing_silent_failed_and_cancelled() -> Result<()> {
        let mut p = Permissions::default();
        for (result, expected) in [
            (Ok(Some(true)), AudioCheck::Verified),
            (Ok(Some(false)), AudioCheck::NoAudio),
            (
                Err("device disappeared".into()),
                AudioCheck::Failed("device disappeared".into()),
            ),
            (Ok(None), AudioCheck::Idle),
        ] {
            p.tx.send(Event::System(0, result))?;
            assert!(p.poll(false));
            assert_eq!(p.system_audio, expected);
            assert!(!p.poll(false));
        }
        p.tx.send(Event::Accessibility(Ok(false)))?;
        assert!(p.poll(false));
        assert_eq!(p.accessibility, Some(false));
        p.tx.send(Event::Accessibility(Err("helper unavailable".into())))?;
        assert!(p.poll(false));
        assert_eq!(p.accessibility, None);
        assert_eq!(p.error.as_deref(), Some("helper unavailable"));
        p.tx.send(Event::Accessibility(Ok(true)))?;
        assert!(p.poll(false));
        assert_eq!(p.accessibility, Some(true));
        assert!(p.error.is_none());
        p.last_probe = Some(Instant::now());
        p.refresh();
        assert!(p.last_probe.is_none());
        Ok(())
    }
    #[test]
    fn permission_labels_explain_every_state_and_checking_is_not_a_grant() {
        assert_eq!(Access::Unknown.label(), "Checking permission…");
        assert_eq!(Access::NotRequested.label(), "Not enabled");
        assert_eq!(Access::Denied.label(), "Not allowed");
        assert_eq!(Access::Restricted.label(), "Restricted by macOS");
        assert_eq!(Access::Granted.label(), "Allowed");
        assert_eq!(AudioCheck::Idle.label(), "Not checked");
        assert!(AudioCheck::Checking.label().contains("Listening"));
        assert!(AudioCheck::Verified.label().contains("verified"));
        assert!(AudioCheck::NoAudio.label().contains("No audio"));
        assert_eq!(
            AudioCheck::Failed("Device busy".into()).label(),
            "Device busy"
        );
        assert!(!has_signal(
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0001, 0.0001].into_iter()
        ));
        assert!(has_signal([-0.00011].into_iter()));
    }
}
