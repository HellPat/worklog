//! The GPUI app shares the local audio/transcription core with the existing app.
#[cfg(test)]
#[path = "../../../tests/unit/audio_sensor.rs"]
pub(super) mod lifecycle_contracts;
use crate::{
    audio_settings::{AudioSettings, SYSTEM_DEFAULT},
    local_audio::{self, AudioEvent, Capture, CaptureOptions, ModelChoice, Runtime},
};
use anyhow::{Context, Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};

pub struct Session {
    source: Source,
    events: Receiver<AudioEvent>,
    _runtime: Option<Runtime>,
    transcription: Option<Transcription>,
    readiness: Readiness,
    failed_input: bool,
    failed_output: bool,
    pending_devices: BTreeMap<String, u64>,
    recovering_transcription: BTreeSet<String>,
}
struct Transcription {
    desired: bool,
    port: Option<u16>,
    pending: Option<Receiver<Result<(Option<Runtime>, u16)>>>,
    error: Option<String>,
    backend: Arc<dyn StartupBackend>,
    model: ModelChoice,
    directory: PathBuf,
    base: PathBuf,
}
impl Transcription {
    fn enable(&mut self) {
        if self.pending.is_some() || self.port.is_some() {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::channel();
        let backend = self.backend.clone();
        let model = self.model;
        let directory = self.directory.clone();
        let base = self.base.clone();
        self.pending = Some(rx);
        thread::spawn(move || {
            let result = (|| {
                if !base.join("models").join(model.model_file()).is_file() {
                    bail!("The local {} model is not installed", model.short_name());
                }
                backend.runtime(model, &directory)
            })();
            let _ = tx.send(result);
        });
    }
}
pub const RECORD_BUTTON_WIDTH: f32 = 144.;
#[derive(Clone, Debug)]
pub struct CaptureProblem {
    pub summary: String,
    pub help: String,
    pub details: String,
}
impl CaptureProblem {
    pub fn from_error(error: &str) -> Self {
        let lower = error.to_lowercase();
        let (summary, help) = if lower.contains("buffer overflow") {
            (
                "Recording stopped because audio could not be processed in time",
                "Try recording again. If it repeats, choose another transcription engine or audio device in Settings.",
            )
        } else if lower.contains("transcription") && lower.contains("reconnecting") {
            (
                "Reconnecting transcription",
                "Audio capture continues while the local connection recovers.",
            )
        } else if lower.contains("transcription")
            || lower.contains("closed channel")
            || lower.contains("speech runtime")
        {
            (
                "Transcription was interrupted",
                "The local transcription worker stopped. Recorded audio is kept in the audio folder. Try recording again; diagnostic details are saved beside the audio.",
            )
        } else if lower.contains("reconnecting") {
            (
                "Reconnecting audio device",
                "The other source keeps recording. Worklog is retrying this device automatically.",
            )
        } else if lower.contains("permission") || lower.contains("access denied") {
            (
                "Audio permission is required",
                "Allow audio access in macOS Privacy & Security, then try recording again.",
            )
        } else if error.starts_with("system audio:") {
            (
                "System audio is unavailable",
                "Check the output device in Settings. Expand details for the actual device error.",
            )
        } else if error.starts_with("microphone:") {
            (
                "Microphone audio is unavailable",
                "Check the microphone device in Settings. Expand details for the actual device error.",
            )
        } else {
            (
                "Recording could not start",
                "Check the selected audio devices and local transcription engine in Settings.",
            )
        };
        Self {
            summary: summary.into(),
            help: help.into(),
            details: error.into(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonState {
    Idle,
    Starting,
    Switching,
    Reconnecting,
    OnAir,
    Finishing,
}
impl ButtonState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Record",
            Self::Starting => "Starting…",
            Self::Switching => "Switching…",
            Self::Reconnecting => "Reconnecting…",
            Self::OnAir => "Stop",
            Self::Finishing => "Finishing…",
        }
    }
}
#[derive(Default)]
struct Readiness {
    pending: BTreeSet<String>,
    failed: bool,
    announced: bool,
}
impl Readiness {
    fn new(sources: &[&str]) -> Self {
        Self {
            pending: sources.iter().map(|source| (*source).into()).collect(),
            ..Default::default()
        }
    }
    fn ready(&self) -> bool {
        self.pending.is_empty() && !self.failed
    }
    fn source_ready(&mut self, source: &str) {
        self.pending.remove(source);
    }
    fn take_cue(&mut self) -> bool {
        if self.ready() && !self.announced {
            self.announced = true;
            true
        } else {
            false
        }
    }
}
enum Source {
    Live(Capture),
    Fixture {
        worker: thread::JoinHandle<()>,
        stop: Arc<AtomicBool>,
        levels: Arc<local_audio::Levels>,
    },
}
impl Source {
    fn stop(&mut self) {
        match self {
            Self::Live(capture) => capture.stop(),
            Self::Fixture { stop, .. } => stop.store(true, Ordering::Relaxed),
        }
    }
    fn finished(&self) -> bool {
        match self {
            Self::Live(capture) => capture.finished(),
            Self::Fixture { worker, .. } => worker.is_finished(),
        }
    }
    fn levels(&self) -> (f32, f32) {
        match self {
            Self::Live(capture) => capture.levels.values(),
            Self::Fixture { levels, .. } => levels.values(),
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.source.stop();
    }
}
pub struct Preparation {
    result: Receiver<Result<Session>>,
    cancelled: bool,
    devices: AudioSettings,
}
#[derive(Default)]
pub enum Recording {
    #[default]
    Idle,
    Preparing(Preparation),
    Running(Session),
    Finishing(Session),
}
impl Recording {
    /// Idempotent: stopping an idle/finishing session never starts a new one.
    pub fn stop(&mut self) {
        *self = match std::mem::take(self) {
            Self::Running(mut session) => {
                session.source.stop();
                Self::Finishing(session)
            }
            Self::Preparing(mut pending) => {
                pending.cancelled = true;
                Self::Preparing(pending)
            }
            other => other,
        };
    }
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running(_)) || matches!(self,Self::Preparing(p) if !p.cancelled)
    }
    pub fn is_finishing(&self) -> bool {
        matches!(self, Self::Finishing(_)) || matches!(self,Self::Preparing(p) if p.cancelled)
    }
    pub fn is_starting(&self) -> bool {
        matches!(self,Self::Preparing(p) if !p.cancelled)
            || matches!(self, Self::Running(session) if !session.readiness.ready())
    }
    pub fn button_state(&self) -> ButtonState {
        match self {
            Self::Idle => ButtonState::Idle,
            Self::Preparing(p) => {
                if p.cancelled {
                    ButtonState::Finishing
                } else {
                    ButtonState::Starting
                }
            }
            Self::Finishing(_) => ButtonState::Finishing,
            Self::Running(session) if !session.recovering_transcription.is_empty() => {
                ButtonState::Reconnecting
            }
            Self::Running(session) if !session.pending_devices.is_empty() => ButtonState::Switching,
            Self::Running(session) if session.readiness.ready() => ButtonState::OnAir,
            _ => ButtonState::Starting,
        }
    }
    pub fn take_on_air_cue(&mut self) -> bool {
        match self {
            Self::Running(session) => session.readiness.take_cue(),
            _ => false,
        }
    }
    pub fn switching_source(&self, output: bool) -> bool {
        matches!(self,Self::Running(session) if session.pending_devices.contains_key(if output {"system audio"} else {"microphone"}))
    }
    pub fn transcript_phase(&self) -> crate::host::protocol::Phase {
        use crate::host::protocol::Phase;
        let session = match self {
            Self::Running(s) | Self::Finishing(s) => s,
            Self::Preparing(p) => {
                return if p.devices.transcribe {
                    Phase::Starting
                } else {
                    Phase::Stopped
                };
            }
            Self::Idle => return Phase::Stopped,
        };
        let Some(transcription) = &session.transcription else {
            return Phase::Running;
        };
        if !transcription.desired {
            Phase::Stopped
        } else if transcription.error.is_some() {
            Phase::Failed
        } else if transcription.pending.is_some() {
            Phase::Starting
        } else {
            Phase::Running
        }
    }
    pub fn set_devices(&mut self, devices: &AudioSettings) -> bool {
        if let Self::Preparing(pending) = self {
            pending.devices = devices.clone();
            return true;
        }
        let Self::Running(session) = self else {
            return false;
        };
        let Source::Live(capture) = &session.source else {
            return false;
        };
        let mut changed = capture
            .retaining
            .swap(devices.retain_audio, Ordering::Relaxed)
            != devices.retain_audio;
        if let Some(transcription) = &mut session.transcription {
            changed |= transcription.desired != devices.transcribe;
            transcription.desired = devices.transcribe;
            if devices.transcribe {
                transcription.enable();
                capture
                    .set_transcription(transcription.port.map(|port| (port, transcription.model)));
            } else {
                capture.set_transcription(None);
            }
        }
        for (source, output, selected) in [
            ("microphone", false, &devices.input),
            ("system audio", true, &devices.output),
        ] {
            let selected = if selected == SYSTEM_DEFAULT {
                ""
            } else {
                selected
            };
            if let Some(generation) = capture.set_device(output, selected) {
                session.pending_devices.insert(source.into(), generation);
                session.readiness.pending.insert(source.into());
                if output {
                    session.failed_output = false;
                } else {
                    session.failed_input = false;
                }
                changed = true;
            }
        }
        changed
    }
    pub fn toggle(
        &mut self,
        devices: &AudioSettings,
        model: ModelChoice,
        directory: &Path,
    ) -> Result<()> {
        *self = match std::mem::take(self) {
            Self::Running(mut session) => {
                session.source.stop();
                Self::Finishing(session)
            }
            Self::Finishing(session) => {
                *self = Self::Finishing(session);
                bail!("Finishing the previous recording");
            }
            Self::Preparing(mut pending) => {
                pending.cancelled = true;
                Self::Preparing(pending)
            }
            Self::Idle => {
                let startup_devices = devices.clone();
                let directory = directory.to_owned();
                Self::prepare(devices.clone(), move || {
                    Session::start(&startup_devices, model, &directory)
                })?
            }
        };
        Ok(())
    }
    fn prepare(
        devices: AudioSettings,
        start: impl FnOnce() -> Result<Session> + Send + 'static,
    ) -> Result<Self> {
        let (tx, result) = mpsc::channel();
        thread::Builder::new()
            .name("worklog-startup".into())
            .spawn(move || {
                let _ = tx.send(start());
            })?;
        Ok(Self::Preparing(Preparation {
            result,
            cancelled: false,
            devices,
        }))
    }
    pub fn poll(&mut self) -> Vec<AudioEvent> {
        if let Self::Preparing(pending) = self {
            match pending.result.try_recv() {
                Ok(Ok(mut session)) => {
                    let cancelled = pending.cancelled;
                    let devices = pending.devices.clone();
                    if cancelled {
                        session.source.stop();
                        *self = Self::Finishing(session);
                    } else {
                        *self = Self::Running(session);
                        self.set_devices(&devices);
                    }
                }
                Ok(Err(error)) => {
                    let cancelled = pending.cancelled;
                    *self = Self::Idle;
                    if cancelled {
                        return vec![];
                    }
                    return vec![AudioEvent::Error(format!("Recording startup: {error:#}"))];
                }
                Err(mpsc::TryRecvError::Empty) => return vec![],
                Err(mpsc::TryRecvError::Disconnected) => {
                    *self = Self::Idle;
                    return vec![AudioEvent::Error("Recording startup worker stopped".into())];
                }
            }
        }
        let (events, finished, failed) = match self {
            Self::Idle | Self::Preparing(_) => return vec![],
            Self::Running(session) | Self::Finishing(session) => {
                let mut events = session.events.try_iter().collect::<Vec<_>>();
                if let Some(transcription) = &mut session.transcription {
                    let result =
                        transcription
                            .pending
                            .as_ref()
                            .and_then(|rx| match rx.try_recv() {
                                Ok(result) => Some(result),
                                Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                                    anyhow::anyhow!("Transcription startup worker stopped"),
                                )),
                                Err(mpsc::TryRecvError::Empty) => None,
                            });
                    if let Some(result) = result {
                        transcription.pending = None;
                        match result {
                            Ok((runtime, port)) => {
                                session._runtime = runtime;
                                transcription.port = Some(port);
                                if let Source::Live(capture) = &session.source {
                                    capture.set_transcription(
                                        transcription
                                            .desired
                                            .then_some((port, transcription.model)),
                                    );
                                }
                            }
                            Err(error) => {
                                transcription.error = Some(error.to_string());
                                events
                                    .push(AudioEvent::TranscriptionUnavailable(error.to_string()));
                            }
                        }
                    }
                }
                let mut fatal = false;
                for event in &events {
                    match event {
                        AudioEvent::TranscriptionConnection { source, recovering } => {
                            if *recovering {
                                session.recovering_transcription.insert(source.clone());
                            } else {
                                session.recovering_transcription.remove(source);
                            }
                        }
                        AudioEvent::Recovering {
                            source, generation, ..
                        } => {
                            if session
                                .pending_devices
                                .get(source)
                                .is_none_or(|pending| pending <= generation)
                            {
                                session.pending_devices.insert(source.clone(), *generation);
                            }
                        }
                        AudioEvent::SourceReady { source } => {
                            if !session.pending_devices.contains_key(source) {
                                session.readiness.source_ready(source);
                            }
                        }
                        AudioEvent::DeviceReady { source, generation } => {
                            if session.pending_devices.get(source).copied().unwrap_or(0)
                                == *generation
                            {
                                session.pending_devices.remove(source);
                                if source == "microphone" {
                                    session.failed_input = false;
                                } else if source == "system audio" {
                                    session.failed_output = false;
                                }
                                session.readiness.source_ready(source);
                            }
                        }
                        AudioEvent::Ready if matches!(session.source, Source::Fixture { .. }) => {
                            session.readiness.source_ready("fixture")
                        }
                        AudioEvent::Error(error) => {
                            let failed_source = if error.starts_with("microphone:") {
                                Some("microphone")
                            } else if error.starts_with("system audio:") {
                                Some("system audio")
                            } else {
                                None
                            };
                            if let Some(source) = failed_source {
                                session.pending_devices.remove(source);
                                session.readiness.pending.remove(source);
                            }
                            if !session.readiness.announced {
                                session.readiness.failed = true;
                                fatal = true;
                            }
                            if error.starts_with("system audio:") {
                                session.failed_output = true;
                            } else if error.starts_with("microphone:") {
                                session.failed_input = true;
                            } else {
                                fatal = true;
                            }
                        }
                        _ => {}
                    }
                }
                fatal |= session.failed_input && session.failed_output;
                if fatal {
                    session.source.stop();
                }
                // A model being loaded owns a child process. Reap its result
                // before the sensor exits, even if capture has already drained.
                let finished = session.source.finished()
                    && session
                        .transcription
                        .as_ref()
                        .is_none_or(|t| t.pending.is_none());
                if finished {
                    events.extend(session.events.try_iter());
                }
                (events, finished, fatal)
            }
        };
        if finished {
            *self = Self::Idle;
        } else if failed && self.is_running() {
            if let Self::Running(session) = std::mem::take(self) {
                *self = Self::Finishing(session);
            }
        }
        events
    }
    pub fn source_levels(&self) -> (f32, f32) {
        match self {
            Self::Running(session) if session.readiness.ready() => session.source.levels(),
            _ => (0., 0.),
        }
    }
    pub fn input_level(&self) -> f32 {
        match self {
            Self::Running(session) => session.source.levels().0,
            _ => 0.,
        }
    }
    pub fn audio_active(&self) -> bool {
        match self {
            Self::Running(session) => {
                let (a, b) = session.source.levels();
                a > 0.012 || b > 0.012
            }
            _ => false,
        }
    }
    pub fn levels(&self) -> [f32; 5] {
        let Self::Running(session) = self else {
            return [0.; 5];
        };
        if !session.readiness.ready() {
            return [0.; 5];
        }
        let (input, output) = session.source.levels();
        bars(meter_level(
            (if session.failed_input { 0. } else { input }).max(if session.failed_output {
                0.
            } else {
                output
            }),
        ))
    }
}
impl Session {
    fn start(devices: &AudioSettings, model: ModelChoice, directory: &Path) -> Result<Self> {
        let base =
            PathBuf::from(std::env::var("HOME")?).join("Library/Application Support/team-up");
        Self::start_with(
            devices,
            model,
            directory,
            &base,
            std::env::var_os("WORKLOG_AUDIO_FIXTURE").map(PathBuf::from),
            Arc::new(NativeStartup),
        )
    }
    fn start_with(
        devices: &AudioSettings,
        model: ModelChoice,
        directory: &Path,
        base: &Path,
        fixture: Option<PathBuf>,
        backend: Arc<dyn StartupBackend>,
    ) -> Result<Self> {
        if devices.transcribe && !base.join("models").join(model.model_file()).is_file() {
            bail!("The local {} model is not installed", model.short_name());
        }
        let (runtime, port) = if devices.transcribe {
            backend.runtime(model, directory)?
        } else {
            (None, 0)
        };
        let transcription = Transcription {
            desired: devices.transcribe,
            port: devices.transcribe.then_some(port),
            pending: None,
            error: None,
            backend: backend.clone(),
            model,
            directory: directory.into(),
            base: base.into(),
        };
        let (tx, events) = mpsc::channel();
        let source = if let Some(path) = fixture {
            let stop = Arc::new(AtomicBool::new(false));
            let levels = Arc::new(local_audio::Levels::default());
            let worker_stop = stop.clone();
            let worker_levels = levels.clone();
            let transcribe = devices.transcribe;
            let retain_audio = devices.retain_audio;
            let directory = directory.to_owned();
            let worker = thread::spawn(move || {
                let result = (|| -> Result<()> {
                    if retain_audio {
                        std::fs::create_dir_all(&directory)?;
                        std::fs::copy(
                            &path,
                            directory.join(format!("fixture-{}.wav", uuid::Uuid::new_v4())),
                        )?;
                    }
                    if transcribe {
                        backend.stream(port, &path, model, tx.clone(), worker_levels)?;
                    } else {
                        tx.send(AudioEvent::Ready)?;
                    }
                    Ok(())
                })();
                worker_stop.store(true, Ordering::Relaxed);
                if let Err(error) = result {
                    let _ = tx.send(AudioEvent::Error(format!("{error:#}")));
                }
            });
            Source::Fixture {
                worker,
                stop,
                levels,
            }
        } else {
            std::fs::create_dir_all(directory).context("Cannot create the local audio folder")?;
            let selected = |device: &str| {
                if device == SYSTEM_DEFAULT {
                    String::new()
                } else {
                    device.to_owned()
                }
            };
            Source::Live(backend.capture(
                port,
                vec![
                    ("microphone".into(), false, selected(&devices.input)),
                    ("system audio".into(), true, selected(&devices.output)),
                ],
                CaptureOptions {
                    transcribe: devices.transcribe,
                    model,
                    audio_directory: Some(directory.into()),
                    retain_audio: devices.retain_audio,
                    microphone_muted: false,
                },
                tx,
            ))
        };
        let readiness = Readiness::new(if matches!(source, Source::Fixture { .. }) {
            &["fixture"]
        } else {
            &["microphone", "system audio"]
        });
        Ok(Self {
            source,
            events,
            _runtime: runtime,
            transcription: Some(transcription),
            readiness,
            failed_input: false,
            failed_output: false,
            pending_devices: BTreeMap::new(),
            recovering_transcription: BTreeSet::new(),
        })
    }
}
/// External startup effects are injected together; session lifecycle stays shared.
trait StartupBackend: Send + Sync + 'static {
    fn runtime(&self, model: ModelChoice, directory: &Path) -> Result<(Option<Runtime>, u16)>;
    fn capture(
        &self,
        port: u16,
        selections: Vec<(String, bool, String)>,
        options: CaptureOptions,
        events: mpsc::Sender<AudioEvent>,
    ) -> Capture;
    fn stream(
        &self,
        port: u16,
        path: &Path,
        model: ModelChoice,
        events: mpsc::Sender<AudioEvent>,
        levels: Arc<local_audio::Levels>,
    ) -> Result<()>;
}
struct NativeStartup;
impl StartupBackend for NativeStartup {
    fn runtime(&self, model: ModelChoice, directory: &Path) -> Result<(Option<Runtime>, u16)> {
        let runtime = if model == ModelChoice::Whisper {
            None
        } else {
            Some(Runtime::start_with_model_logged(model, Some(directory))?)
        };
        let port = runtime.as_ref().map(|runtime| runtime.port).unwrap_or(0);
        Ok((runtime, port))
    }
    fn capture(
        &self,
        port: u16,
        selections: Vec<(String, bool, String)>,
        options: CaptureOptions,
        events: mpsc::Sender<AudioEvent>,
    ) -> Capture {
        crate::local_audio::install_output_filter(crate::platform_os::exclude_spotify_audio);
        Capture::start(port, selections, options, events)
    }
    fn stream(
        &self,
        port: u16,
        path: &Path,
        model: ModelChoice,
        events: mpsc::Sender<AudioEvent>,
        levels: Arc<local_audio::Levels>,
    ) -> Result<()> {
        local_audio::stream_wav_with_levels(port, path, model, events, Some(levels))
    }
}
#[cfg(test)]
#[path = "../../../tests/unit/audio_startup.rs"]
mod startup_contracts;
fn meter_level(rms: f32) -> f32 {
    if !rms.is_finite() || rms < 0.006 {
        0.
    } else {
        ((20. * rms.log10() + 44.) / 38.).clamp(0., 1.)
    }
}
fn bars(level: f32) -> [f32; 5] {
    [0.55, 0.8, 1., 0.8, 0.55].map(|weight| weight * level)
}
pub fn icon_pixels(levels: [f32; 5], recording: bool) -> Vec<u8> {
    let mut pixels = vec![0; 24 * 24 * 4];
    let color = if recording {
        [230, 107, 114, 255]
    } else {
        [150, 155, 164, 255]
    };
    for (i, level) in levels.into_iter().enumerate() {
        let height = 3 + (level.clamp(0., 1.) * 17.) as usize;
        for y in (24 - height) / 2..(24 + height) / 2 {
            for x in 2 + i * 4..5 + i * 4 {
                pixels[(y * 24 + x) * 4..(y * 24 + x + 1) * 4].copy_from_slice(&color);
            }
        }
    }
    pixels
}

/// A short, original two-tone cue; no external sound assets or player UI.
pub fn on_air_wave() -> Vec<u8> {
    let rate = 44_100_u32;
    let count = (rate as f32 * 0.26) as usize;
    let mut pcm = Vec::with_capacity(count * 2);
    for index in 0..count {
        let time = index as f32 / rate as f32;
        let (local, frequency) = if time < 0.12 {
            (time, 660.)
        } else {
            (time - 0.12, 880.)
        };
        let duration = if time < 0.12 { 0.12 } else { 0.14 };
        let envelope = (local / 0.008).min(1.) * ((duration - local) / 0.035).clamp(0., 1.);
        let sample =
            (0.22 * envelope * (std::f32::consts::TAU * frequency * local).sin() * i16::MAX as f32)
                as i16;
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    let mut wave = Vec::with_capacity(44 + pcm.len());
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16_u32.to_le_bytes());
    wave.extend_from_slice(&1_u16.to_le_bytes());
    wave.extend_from_slice(&1_u16.to_le_bytes());
    wave.extend_from_slice(&rate.to_le_bytes());
    wave.extend_from_slice(&(rate * 2).to_le_bytes());
    wave.extend_from_slice(&2_u16.to_le_bytes());
    wave.extend_from_slice(&16_u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wave.extend(pcm);
    wave
}
pub fn play_on_air() {
    let muted = std::env::var_os("WORKLOG_AUDIO_FIXTURE").is_some()
        || std::env::var_os("WORKLOG_MUTE_CUES").is_some();
    let _ = play_on_air_with(muted, std::process::Command::new("/usr/bin/afplay"));
}
fn play_on_air_with(
    muted: bool,
    mut player: std::process::Command,
) -> Option<thread::JoinHandle<Result<()>>> {
    if muted {
        return None;
    }
    Some(thread::spawn(move || {
        use std::{io::Write, process::Stdio};
        let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
        file.write_all(&on_air_wave())?;
        player
            .args(["-v", "0.35"])
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        Ok(())
    }))
}
#[cfg(test)]
mod tests {
    #[test]
    fn internal_failures_do_not_blame_os_permissions() {
        use super::*;
        let problem = CaptureProblem::from_error(
            "system audio: transcription worker: sending on a closed channel",
        );
        assert_eq!(problem.summary, "Transcription was interrupted");
        assert!(!problem.help.contains("Privacy"));
        assert_eq!(
            CaptureProblem::from_error("system audio: Audio device interrupted; reconnecting")
                .summary,
            "Reconnecting audio device"
        );
    }
    #[test]
    fn term_stops_and_persists_delayed_final() -> Result<()> {
        use super::*;
        use std::time::{Duration, Instant};
        const CHILD: &str = "WORKLOG_SHUTDOWN_TEST_DIR";
        if let Some(directory) = std::env::var_os(CHILD) {
            let directory = PathBuf::from(directory);
            crate::shutdown::install_signals()?;
            let store = crate::Store::open(&directory.join("test.sqlite"))?;
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let (tx, events) = mpsc::channel();
            let worker = thread::spawn(move || {
                while !worker_stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                // Final recognition can take much longer than GPUI's 200 ms quit budget.
                thread::sleep(Duration::from_millis(350));
                let now = chrono::Utc::now();
                tx.send(AudioEvent::Transcript(crate::model::Segment {
                    id: uuid::Uuid::new_v4(),
                    source: "microphone".into(),
                    start: now,
                    end: now + chrono::Duration::seconds(1),
                    text: "Final words after termination".into(),
                }))
                .unwrap();
            });
            let mut recording = Recording::Running(Session {
                source: Source::Fixture {
                    worker,
                    stop,
                    levels: Arc::default(),
                },
                events,
                _runtime: None,
                transcription: None,
                readiness: Readiness::default(),
                failed_input: false,
                failed_output: false,
                pending_devices: BTreeMap::new(),
                recovering_transcription: BTreeSet::new(),
            });
            std::fs::write(directory.join("ready"), "ready")?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                anyhow::ensure!(Instant::now() < deadline, "Shutdown did not finish");
                if crate::shutdown::requested() {
                    // Repeated stop calls must retain the same finishing session.
                    recording.stop();
                }
                for event in recording.poll() {
                    if let AudioEvent::Transcript(segment) = event {
                        store.ingest_segment(&segment)?;
                    }
                }
                if crate::shutdown::requested() && matches!(recording, Recording::Idle) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(store.utterances()?.len(), 1);
            return Ok(());
        }
        let directory = tempfile::tempdir()?;
        let log = std::fs::File::create(directory.path().join("child.log"))?;
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "slices::audio::sensor::tests::term_stops_and_persists_delayed_final",
                "--nocapture",
            ])
            .env(CHILD, directory.path())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(15);
        while !directory.path().join("ready").exists() {
            if child.try_wait()?.is_some() || Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!(
                    "Child failed before readiness: {}",
                    std::fs::read_to_string(directory.path().join("child.log"))?
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
        let sent = std::process::Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()?;
        assert!(sent.success());
        loop {
            if let Some(status) = child.try_wait()? {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Child did not drain on TERM");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let store = crate::Store::open(&directory.path().join("test.sqlite"))?;
        assert_eq!(store.utterances()?[0].text, "Final words after termination");
        Ok(())
    }
    #[test]
    fn switching_waits_for_the_selected_device_and_does_not_play_another_start_cue() {
        use super::*;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::Relaxed) {
                thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        let (tx, events) = mpsc::channel();
        let mut pending = BTreeMap::new();
        pending.insert("microphone".to_owned(), 2);
        let mut recording = Recording::Running(Session {
            source: Source::Fixture {
                worker,
                stop,
                levels: Arc::default(),
            },
            events,
            _runtime: None,
            transcription: None,
            readiness: Readiness {
                pending: ["microphone".to_owned()].into_iter().collect(),
                failed: false,
                announced: true,
            },
            failed_input: false,
            failed_output: false,
            pending_devices: pending,
            recovering_transcription: BTreeSet::new(),
        });
        tx.send(AudioEvent::DeviceReady {
            source: "microphone".into(),
            generation: 1,
        })
        .unwrap();
        recording.poll();
        assert_eq!(recording.button_state(), ButtonState::Switching);
        tx.send(AudioEvent::DeviceReady {
            source: "microphone".into(),
            generation: 2,
        })
        .unwrap();
        recording.poll();
        assert_eq!(recording.button_state(), ButtonState::OnAir);
        assert!(!recording.take_on_air_cue());
    }

    use super::*;
    #[test]
    fn on_air_waits_for_every_source_and_announces_only_once() {
        let mut gate = Readiness::new(&["microphone", "system audio"]);
        assert!(!gate.take_cue());
        gate.source_ready("microphone");
        gate.source_ready("microphone");
        assert!(!gate.ready());
        assert!(!gate.take_cue());
        gate.source_ready("system audio");
        assert!(gate.ready());
        assert!(gate.take_cue());
        assert!(!gate.take_cue());
        let mut failed = Readiness::new(&["microphone", "system audio"]);
        failed.source_ready("microphone");
        failed.failed = true;
        failed.source_ready("system audio");
        assert!(!failed.ready());
        assert!(!failed.take_cue());
    }
    #[test]
    fn on_air_cue_is_a_short_valid_quiet_pcm_wave() -> Result<()> {
        let mut wave = hound::WavReader::new(std::io::Cursor::new(on_air_wave()))?;
        assert_eq!(wave.spec().sample_rate, 44_100);
        assert_eq!(wave.spec().channels, 1);
        let samples = wave
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!((11_000..12_000).contains(&samples.len()));
        assert_eq!(samples[0], 0);
        assert!(samples.iter().any(|sample| *sample > 1000));
        assert!(samples.iter().all(|sample| sample.unsigned_abs() < 8000));
        Ok(())
    }
    #[test]
    fn meter_depends_on_audio_not_time() {
        assert_eq!(meter_level(0.), 0.);
        assert_eq!(meter_level(0.001), 0.);
        assert_eq!(meter_level(f32::NAN), 0.);
        let quiet = bars(meter_level(0.03));
        let loud = bars(meter_level(0.3));
        assert_ne!(quiet, loud);
        assert_ne!(icon_pixels(quiet, true), icon_pixels(loud, true));
        assert_eq!(bars(meter_level(0.03)), quiet);
        assert_eq!(Recording::default().levels(), [0.; 5]);
    }
    #[test]
    fn spoken_fixture_has_variable_levels() -> Result<()> {
        let mut reader = hound::WavReader::new(std::io::Cursor::new(include_bytes!(
            "../../../../../fixtures/asr/spoken.wav"
        )))?;
        let samples = reader
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let levels = samples
            .chunks(512)
            .map(|chunk| {
                meter_level(
                    (chunk
                        .iter()
                        .map(|s| (f32::from(*s) / 32768.).powi(2))
                        .sum::<f32>()
                        / chunk.len() as f32)
                        .sqrt(),
                )
            })
            .collect::<Vec<_>>();
        assert!(levels.iter().any(|level| *level > 0.));
        assert!(levels.windows(2).any(|pair| pair[0] != pair[1]));
        Ok(())
    }
}

#[cfg(test)]
mod capture_problem_tests {
    use super::*;
    #[test]
    fn overflow_is_not_presented_as_missing_permission() {
        let raw = "microphone: Audio buffer overflow; recording stopped to avoid silent data loss";
        let problem = CaptureProblem::from_error(raw);
        assert!(problem.summary.contains("processed in time"));
        assert!(!problem.help.to_lowercase().contains("permission"));
        assert_eq!(problem.details, raw);
    }

    #[test]
    fn source_errors_have_actionable_help_and_preserve_original_details() {
        for prefix in ["system audio:", "microphone:"] {
            let raw = format!("{prefix} native device failed: \nfull diagnostic");
            let problem = CaptureProblem::from_error(&raw);
            assert_eq!(problem.details, raw);
            assert!(problem.help.contains("Settings"));
            assert!(!problem.help.contains("Privacy"));
        }
        let denied = CaptureProblem::from_error("system audio: permission denied");
        assert!(denied.help.contains("Privacy & Security"));
    }
}

#[cfg(test)]
mod startup_feedback_tests {
    use super::*;
    #[test]
    fn initialization_is_visible_before_slow_work_finishes_and_can_be_cancelled() -> Result<()> {
        let (release, gate) = mpsc::channel();
        let (entered, started) = mpsc::channel();
        let mut recording = Recording::prepare(AudioSettings::default(), move || {
            let _ = entered.send(());
            let _ = gate.recv();
            bail!("Delayed test startup failure")
        })?;
        started.recv_timeout(std::time::Duration::from_secs(2))?;
        assert_eq!(recording.button_state(), ButtonState::Starting);
        assert!(recording.is_starting());
        assert!(recording.poll().is_empty());
        recording.stop();
        assert_eq!(recording.button_state(), ButtonState::Finishing);
        release.send(())?;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while recording.is_finishing() && std::time::Instant::now() < until {
            assert!(recording.poll().is_empty());
            thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(recording.button_state(), ButtonState::Idle);
        assert!(!recording.take_on_air_cue());
        Ok(())
    }
    #[test]
    fn background_startup_failure_is_reported_without_blocking_the_button() -> Result<()> {
        let (release, gate) = mpsc::channel();
        let mut recording = Recording::prepare(AudioSettings::default(), move || {
            let _ = gate.recv();
            bail!("Missing test model")
        })?;
        assert_eq!(recording.button_state(), ButtonState::Starting);
        release.send(())?;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = vec![];
        while recording.is_running() && std::time::Instant::now() < until {
            events.extend(recording.poll());
            thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            matches!(events.as_slice(),[AudioEvent::Error(error)] if error.contains("Missing test model"))
        );
        assert_eq!(recording.button_state(), ButtonState::Idle);
        Ok(())
    }
}

#[cfg(test)]
mod late_start_cancellation_tests {
    use super::*;
    #[test]
    fn cancelling_initialization_stops_a_late_session_before_it_can_go_on_air() -> Result<()> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (release, gate) = mpsc::channel();
        let mut recording = Recording::prepare(AudioSettings::default(), move || {
            let _ = gate.recv();
            let worker_stop = stop.clone();
            let worker = thread::spawn(move || {
                while !worker_stop.load(Ordering::Relaxed) {
                    thread::sleep(std::time::Duration::from_millis(1));
                }
            });
            let (_, events) = mpsc::channel();
            Ok(Session {
                source: Source::Fixture {
                    worker,
                    stop,
                    levels: Arc::new(local_audio::Levels::default()),
                },
                events,
                _runtime: None,
                transcription: None,
                readiness: Readiness::new(&["fixture"]),
                failed_input: false,
                failed_output: false,
                pending_devices: Default::default(),
                recovering_transcription: Default::default(),
            })
        })?;
        recording.stop();
        recording.stop();
        release.send(())?;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while recording.is_finishing() && std::time::Instant::now() < until {
            assert!(recording.poll().is_empty());
            assert!(!recording.take_on_air_cue());
            thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(stopped.load(Ordering::Relaxed));
        assert_eq!(recording.button_state(), ButtonState::Idle);
        Ok(())
    }
}
