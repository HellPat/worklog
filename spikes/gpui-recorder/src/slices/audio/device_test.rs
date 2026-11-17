//! Explicit, short device tests. No recording files or transcription.
#[cfg(test)]
#[path = "../../../tests/unit/device_probes.rs"]
mod canned_contracts;
#[cfg(test)]
use crate::local_audio::canned::{Clock as DeviceTime, default_host};
use crate::time_source::TimeSource;
use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
#[cfg(not(test))]
use {crate::time_source::SystemTime as DeviceTime, cpal::default_host};
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Microphone,
    Output,
    Finished(String),
    Failed(String),
}
pub struct Tests {
    pub state: State,
    pub output: bool,
    levels: Arc<crate::local_audio::Levels>,
    cancel: Option<Arc<AtomicBool>>,
    rx: Option<mpsc::Receiver<Result<String, String>>>,
}
impl Default for Tests {
    fn default() -> Self {
        Self {
            state: State::Idle,
            output: false,
            levels: Arc::default(),
            cancel: None,
            rx: None,
        }
    }
}
impl Tests {
    pub fn level(&self) -> f32 {
        self.levels.values().0
    }
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Microphone | State::Output)
    }
    pub fn cancel(&mut self) {
        if let Some(stop) = self.cancel.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.state = State::Idle;
    }
    pub fn start(&mut self, output: bool, selected: String) {
        self.start_with(output, selected, run);
    }
    pub(crate) fn start_with(
        &mut self,
        output: bool,
        selected: String,
        run: impl FnOnce(bool, &str, &AtomicBool, Arc<crate::local_audio::Levels>) -> Result<String>
        + Send
        + 'static,
    ) {
        self.cancel();
        self.output = output;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let levels = self.levels.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.state = if output {
            State::Output
        } else {
            State::Microphone
        };
        std::thread::spawn(move || {
            let result = run(output, &selected, &cancel, levels).map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
    }
    pub fn poll(&mut self) -> bool {
        let result = self.rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "Audio device test ended without a result. Try again.".into(),
            )),
        });
        if let Some(result) = result {
            self.rx = None;
            self.cancel = None;
            self.state = match result {
                Ok(text) => State::Finished(text),
                Err(error) => State::Failed(error),
            };
            return true;
        }
        self.busy()
    }
}
impl Drop for Tests {
    fn drop(&mut self) {
        self.cancel();
    }
}
fn tone(frame: usize, rate: u32) -> f32 {
    let t = frame as f32 / rate as f32;
    if t >= 0.6 {
        return 0.;
    }
    let envelope = (t / 0.025).min(1.) * ((0.6 - t) / 0.08).clamp(0., 1.);
    // Start each note at zero phase instead of relying on floating-point
    // cancellation after an integer number of cycles in the previous note.
    let (hz, phase_time) = if t < 0.3 { (440., t) } else { (660., t - 0.3) };
    (phase_time * hz * std::f32::consts::TAU).sin() * 0.1 * envelope
}
fn run(
    output: bool,
    selected: &str,
    cancel: &AtomicBool,
    levels: Arc<crate::local_audio::Levels>,
) -> Result<String> {
    run_with_host(
        default_host(),
        &DeviceTime::default(),
        output,
        selected,
        cancel,
        levels,
    )
}
fn run_with_host(
    host: impl HostTrait,
    time: &impl TimeSource,
    output: bool,
    selected: &str,
    cancel: &AtomicBool,
    levels: Arc<crate::local_audio::Levels>,
) -> Result<String> {
    let device = if selected == crate::audio_settings::SYSTEM_DEFAULT || selected.is_empty() {
        if output {
            host.default_output_device()
        } else {
            host.default_input_device()
        }
    } else {
        let mut devices = if output {
            host.output_devices()?
        } else {
            host.input_devices()?
        };
        devices.find(|d| d.to_string() == selected)
    }
    .context("Selected device is unavailable")?;
    let config = if output {
        device.default_output_config()?
    } else {
        device.default_input_config()?
    };
    let rate = config.sample_rate();
    let channels = usize::from(config.channels());
    let received = Arc::new(AtomicBool::new(false));
    let seen = received.clone();
    let (tx, rx) = mpsc::channel();
    let error = move |e: cpal::Error| {
        let _ = tx.send(e.to_string());
    };
    let stream = if output {
        let mut frame = 0;
        match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                config.into(),
                move |out: &mut [f32], _| {
                    seen.store(true, Ordering::Relaxed);
                    for values in out.chunks_mut(channels) {
                        values.fill(tone(frame, rate));
                        frame += 1;
                    }
                },
                error,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_output_stream(
                config.into(),
                move |out: &mut [i16], _| {
                    seen.store(true, Ordering::Relaxed);
                    for values in out.chunks_mut(channels) {
                        values.fill((tone(frame, rate) * 32767.) as i16);
                        frame += 1;
                    }
                },
                error,
                None,
            )?,
            _ => bail!("This device format is not supported for testing"),
        }
    } else {
        match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                config.into(),
                move |samples: &[f32], _| {
                    seen.store(true, Ordering::Relaxed);
                    levels.update(false, samples);
                },
                error,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                config.into(),
                move |samples: &[i16], _| {
                    seen.store(true, Ordering::Relaxed);
                    let samples: Vec<_> = samples.iter().map(|s| f32::from(*s) / 32768.).collect();
                    levels.update(false, &samples);
                },
                error,
                None,
            )?,
            _ => bail!("This device format is not supported for testing"),
        }
    };
    stream.play()?;
    let end = time.now() + Duration::from_millis(if output { 850 } else { 8000 });
    while time.now() < end && !cancel.load(Ordering::Relaxed) {
        if let Ok(error) = rx.try_recv() {
            bail!("{error}");
        }
        time.sleep(Duration::from_millis(30));
    }
    drop(stream);
    anyhow::ensure!(
        received.load(Ordering::Relaxed),
        "The device did not deliver audio. Check its permission and connection."
    );
    Ok(if output {
        "Test sound played. Did you hear it in the selected output?"
    } else {
        "Microphone test finished. The meter responds to your voice."
    }
    .into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_sound_is_short_and_quiet() {
        let samples: Vec<_> = (0..48_000).map(|i| tone(i, 48_000)).collect();
        assert_eq!(samples[0], 0.);
        assert!(samples.iter().all(|s| s.abs() <= 0.101));
        assert!(samples.iter().any(|s| s.abs() > 0.08));
        assert!(samples[28_800..].iter().all(|s| *s == 0.));
    }
}

#[cfg(test)]
mod state_contracts {
    use super::*;
    #[test]
    fn completion_error_disconnect_and_cancel_leave_controls_usable() -> Result<()> {
        let mut test = Tests::default();
        assert!(!test.busy());
        assert!(!test.poll());
        assert_eq!(test.level(), 0.);
        for result in [
            Ok::<String, String>("Signal received".into()),
            Err("Device unavailable".into()),
        ] {
            let (tx, rx) = mpsc::channel();
            test.rx = Some(rx);
            test.state = State::Microphone;
            assert!(test.busy());
            assert!(test.poll());
            let expected = match &result {
                Ok(text) => State::Finished(text.clone()),
                Err(error) => State::Failed(error.clone()),
            };
            tx.send(result)?;
            assert!(test.poll());
            assert_eq!(test.state, expected);
            assert!(!test.busy());
            assert!(!test.poll());
        }
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        test.rx = Some(rx);
        test.state = State::Output;
        drop(tx);
        assert!(test.poll());
        assert!(matches!(test.state, State::Failed(_)));
        assert!(!test.busy());
        let cancelled = Arc::new(AtomicBool::new(false));
        test.cancel = Some(cancelled.clone());
        test.state = State::Microphone;
        test.cancel();
        assert!(cancelled.load(Ordering::Relaxed));
        assert_eq!(test.state, State::Idle);
        assert!(!test.poll());
        Ok(())
    }
    #[test]
    fn test_tone_fades_in_and_out_and_is_silent_after_its_duration() {
        assert_eq!(tone(0, 48_000), 0.);
        assert_eq!(tone(28_800, 48_000), 0.);
        assert_eq!(tone(48_000, 48_000), 0.);
        let peak = (0..28_800)
            .map(|n| tone(n, 48_000).abs())
            .fold(0_f32, f32::max);
        assert!(peak > 0.09 && peak <= 0.1);
        assert!(tone(28_799, 48_000).abs() < 0.001);
    }
}
