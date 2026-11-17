use crate::time_source::{SystemTime, TimeSource};
use crate::{echo, model::Segment};
#[cfg(test)]
#[path = "../tests/support/canned_audio.rs"]
pub(crate) mod canned;
#[cfg(test)]
#[path = "../tests/unit/capture_device.rs"]
mod canned_capture_contracts;
#[cfg(test)]
#[path = "../tests/support/canned_speech.rs"]
pub(crate) mod canned_speech;
use anyhow::{Context, Result, bail};
use chrono::{Duration as ChronoDuration, Utc};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde_json::{Value, json};
use std::{
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};
use uuid::Uuid;

type OutputFilter = fn() -> Result<()>;
static OUTPUT_FILTER: std::sync::OnceLock<OutputFilter> = std::sync::OnceLock::new();

/// The native host installs its OS policy before starting any capture workers.
/// The shared core keeps the policy ahead of both retention and transcription.
pub fn install_output_filter(filter: OutputFilter) {
    let _ = OUTPUT_FILTER.set(filter);
}
fn filter_output_with(output: bool, filter: Option<OutputFilter>) -> Result<()> {
    if output && let Some(filter) = filter {
        filter().context("Could not exclude Spotify from system audio")?;
    }
    Ok(())
}
fn filter_output(output: bool) -> Result<()> {
    filter_output_with(output, OUTPUT_FILTER.get().copied())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModelChoice {
    Nemotron,
    Whisper,
    #[default]
    Parakeet,
}
impl ModelChoice {
    pub const ALL: [Self; 3] = [Self::Parakeet, Self::Nemotron, Self::Whisper];
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Nemotron => "Nemotron",
            Self::Whisper => "Whisper",
            Self::Parakeet => "Parakeet",
        }
    }
    pub fn model_file(self) -> &'static str {
        match self {
            Self::Nemotron => "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf",
            Self::Whisper => "ggml-large-v3-turbo-q5_0.bin",
            Self::Parakeet => "parakeet-tdt-0.6b-v3.q8_0.gguf",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Nemotron => "Nemotron 3.5 Streaming · Q8_0",
            Self::Whisper => "Whisper large-v3-turbo · Q5_0",
            Self::Parakeet => "Parakeet TDT v3 · Q8_0",
        }
    }
}
#[derive(Clone)]
pub struct CaptureOptions {
    pub transcribe: bool,
    pub model: ModelChoice,
    pub audio_directory: Option<PathBuf>,
    pub retain_audio: bool,
    pub microphone_muted: bool,
}
pub enum AudioEvent {
    TranscriptionUnavailable(String),
    SourceReady {
        source: String,
    },
    DeviceReady {
        source: String,
        generation: u64,
    },
    Recovering {
        source: String,
        generation: u64,
        message: String,
    },
    TranscriptionConnection {
        source: String,
        recovering: bool,
    },
    Transcript(Segment),
    Partial {
        source: String,
        start: chrono::DateTime<Utc>,
        delta: String,
    },
    Flushed {
        generation: u64,
        source: String,
    },
    Error(String),
    Ready,
}
pub struct Runtime {
    child: Child,
    pub model: ModelChoice,
    pub port: u16,
}
impl Runtime {
    pub fn start() -> Result<Self> {
        Self::start_with_model(ModelChoice::Nemotron)
    }
    pub fn start_with_model(choice: ModelChoice) -> Result<Self> {
        Self::start_with_model_logged(choice, None)
    }
    pub fn start_with_model_logged(
        choice: ModelChoice,
        log_directory: Option<&Path>,
    ) -> Result<Self> {
        if choice == ModelChoice::Whisper {
            bail!("Whisper uses its own local runtime");
        }
        let home = std::env::var("HOME")?;
        let base = PathBuf::from(home).join("Library/Application Support/team-up");
        let corrected =
            base.join("runtime/nemo-speech-0.3.0-worklog1-macos-aarch64-metal/bin/nemo-speech");
        let executable = std::env::var_os("WORKLOG_SPEECH_RUNTIME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if corrected.is_file() {
                    corrected
                } else {
                    base.join("runtime/nemo-speech-0.3.0-macos-aarch64-metal/bin/nemo-speech")
                }
            });
        let stderr = if let Some(directory) = log_directory {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::create_dir_all(directory)?;
            let path = directory.join("speech-runtime.log");
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
                std::fs::rename(&path, path.with_extension("previous.log"))?;
            }
            Stdio::from(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .open(path)?,
            )
        } else {
            Stdio::inherit()
        };
        let model = base.join("models").join(choice.model_file());
        if !model.is_file() {
            bail!(
                "The local {} model is not installed: {}",
                choice.short_name(),
                model.display()
            );
        }
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        drop(listener);
        let child = Command::new(executable)
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--asr-model",
            ])
            .arg(model)
            .args(["--device", "metal", "--no-ui", "--threads", "6"])
            // Keep the server's stdin open independently of the GUI launcher.
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .with_context(|| {
                format!(
                    "Could not start the installed {} runtime",
                    choice.short_name()
                )
            })?;
        Ok(Self {
            child,
            port,
            model: choice,
        })
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn devices(output: bool) -> Vec<String> {
    let host = cpal::default_host();
    let devices = if output {
        host.output_devices()
    } else {
        host.input_devices()
    };
    devices
        .map(|items| items.map(|d| d.to_string()).collect())
        .unwrap_or_default()
}

#[derive(Default)]
pub struct Levels {
    pub input: AtomicU32,
    pub output: AtomicU32,
    input_updated: AtomicU64,
    output_updated: AtomicU64,
}
impl Levels {
    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
    pub fn update(&self, output: bool, samples: &[f32]) {
        let energy = samples
            .iter()
            .map(|sample| {
                if sample.is_finite() {
                    sample.clamp(-1., 1.).powi(2)
                } else {
                    0.
                }
            })
            .sum::<f32>();
        let level = (energy / samples.len().max(1) as f32).sqrt();
        let (value, updated) = if output {
            (&self.output, &self.output_updated)
        } else {
            (&self.input, &self.input_updated)
        };
        value.store(level.to_bits(), Ordering::Relaxed);
        updated.store(Self::now_ms(), Ordering::Release);
    }
    pub fn values(&self) -> (f32, f32) {
        let now = Self::now_ms();
        let read = |value: &AtomicU32, updated: &AtomicU64| {
            if now.saturating_sub(updated.load(Ordering::Acquire)) > 300 {
                0.
            } else {
                f32::from_bits(value.load(Ordering::Relaxed))
            }
        };
        (
            read(&self.input, &self.input_updated),
            read(&self.output, &self.output_updated),
        )
    }
}

pub struct Capture {
    stop: Arc<AtomicBool>,
    pub muted: Arc<AtomicBool>,
    pub retaining: Arc<AtomicBool>,
    pub levels: Arc<Levels>,
    flush_requested: Arc<AtomicU64>,
    workers: Vec<thread::JoinHandle<()>>,
    selections: Vec<(bool, Arc<DeviceSelection>)>,
    recognition: Arc<Mutex<Option<(u16, ModelChoice)>>>,
}
#[derive(Default)]
struct DeviceSelection {
    state: Mutex<(u64, String)>,
}
impl DeviceSelection {
    fn new(selected: String) -> Self {
        Self {
            state: Mutex::new((0, selected)),
        }
    }
    fn current(&self) -> (u64, String) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn set(&self, selected: &str) -> Option<u64> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.1 == selected {
            return None;
        }
        state.0 += 1;
        state.1 = selected.into();
        Some(state.0)
    }
}
// Native capture can reconnect while ASR is finalizing previous audio.
enum DevicePacket {
    Samples(crate::audio_queue::Audio),
    Boundary(chrono::DateTime<Utc>),
}
struct StopDriver(Arc<AtomicBool>);
impl Drop for StopDriver {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct DeviceReadiness {
    ready: bool,
    deadline: Instant,
}
impl DeviceReadiness {
    fn new(output: bool, now: Instant) -> Self {
        Self {
            ready: output,
            deadline: now + Duration::from_secs(10),
        }
    }
    fn timed_out(&self, now: Instant) -> bool {
        !self.ready && now >= self.deadline
    }
}
impl Capture {
    pub fn start(
        port: u16,
        selections: Vec<(String, bool, String)>,
        options: CaptureOptions,
        events: Sender<AudioEvent>,
    ) -> Self {
        Self::start_with_host(port, selections, options, events, cpal::default_host)
    }
    pub(crate) fn start_with_host<H: HostTrait>(
        port: u16,
        selections: Vec<(String, bool, String)>,
        options: CaptureOptions,
        events: Sender<AudioEvent>,
        make_host: impl Fn() -> H + Clone + Send + 'static,
    ) -> Self {
        let recognition = Arc::new(Mutex::new(
            options.transcribe.then_some((port, options.model)),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(options.microphone_muted));
        let retaining = Arc::new(AtomicBool::new(options.retain_audio));
        let levels = Arc::new(Levels::default());
        let flush_requested = Arc::new(AtomicU64::new(0));
        let echo_reference = (selections.iter().any(|(_, output, _)| *output)
            && selections.iter().any(|(_, output, _)| !*output))
        .then(|| Arc::new(echo::Reference::default()));
        let selections: Vec<_> = selections
            .into_iter()
            .map(|(name, output, selected)| {
                (name, output, Arc::new(DeviceSelection::new(selected)))
            })
            .collect();
        let controls = selections
            .iter()
            .map(|(_, output, selection)| (*output, selection.clone()))
            .collect();
        let workers = selections
            .into_iter()
            .map(|(name, output, selected)| {
                let recognition = recognition.clone();
                let stop = stop.clone();
                let events = events.clone();
                let options = options.clone();
                let muted = muted.clone();
                let retaining = retaining.clone();
                let levels = levels.clone();
                let flush_requested = flush_requested.clone();
                let echo_reference = echo_reference.clone();
                let make_host = make_host.clone();
                thread::spawn(move || {
                    if let Err(error) = capture_device(
                        &recognition,
                        &name,
                        output,
                        &selected,
                        &options,
                        &stop,
                        &muted,
                        &retaining,
                        &levels,
                        &flush_requested,
                        echo_reference,
                        &events,
                        make_host,
                    ) {
                        capture_diagnostic(
                            &options,
                            &name,
                            "source-stopped",
                            &format!("{error:#}"),
                        );
                        let _ = events.send(AudioEvent::Error(format!("{name}: {error:#}")));
                    }
                })
            })
            .collect();
        Self {
            stop,
            muted,
            retaining,
            levels,
            flush_requested,
            workers,
            selections: controls,
            recognition,
        }
    }
    pub fn set_transcription(&self, target: Option<(u16, ModelChoice)>) {
        *self
            .recognition
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = target;
    }
    pub fn set_device(&self, output: bool, selected: &str) -> Option<u64> {
        self.selections
            .iter()
            .find(|(is_output, _)| *is_output == output)
            .and_then(|(_, selection)| selection.set(selected))
    }
    pub fn flush(&self) -> u64 {
        self.flush_requested.fetch_add(1, Ordering::SeqCst) + 1
    }
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.workers.iter().all(thread::JoinHandle::is_finished)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn socket_read_can_wait(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

fn connect(port: u16) -> Result<WebSocket<TcpStream>> {
    connect_with_timeout(port, Duration::from_secs(90))
}
fn connect_with_timeout(port: u16, timeout: Duration) -> Result<WebSocket<TcpStream>> {
    let until = Instant::now() + timeout;
    loop {
        let attempt = (|| -> Result<_> {
            let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            let remaining = until
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            let stream = TcpStream::connect_timeout(&address, remaining).with_context(|| {
                format!("Unable to connect to local transcription worker at {address}")
            })?;
            // Configure the handshake too: an accepted TCP connection does not
            // mean the worker is ready to answer the WebSocket upgrade.
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(remaining))?;
            stream.set_write_timeout(Some(remaining))?;
            let (socket, _) = tungstenite::client(
                format!("ws://127.0.0.1:{port}/v1/audio/transcriptions/realtime"),
                stream,
            )?;
            Ok(socket)
        })();
        match attempt {
            Ok(mut socket) => {
                socket
                    .get_mut()
                    .set_read_timeout(Some(Duration::from_millis(10)))?;
                socket
                    .get_mut()
                    .set_write_timeout(Some(Duration::from_secs(5)))?;
                confirm_transcription_ready(&mut socket, until)?;
                return Ok(socket);
            }
            Err(error) if Instant::now() >= until => return Err(error.into()),
            Err(_) => thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn confirm_transcription_ready<S: std::io::Read + std::io::Write>(
    socket: &mut WebSocket<S>,
    until: Instant,
) -> Result<()> {
    socket.send(Message::Text(json!({"type":"session.update", "session":{"sample_rate":16000,"word_timestamps":true,"endpointing_ms":1500}}).to_string().into()))?;
    loop {
        if Instant::now() >= until {
            bail!("Speech runtime did not confirm transcription readiness");
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let event: Value = serde_json::from_str(&text)?;
                match event["type"].as_str() {
                    Some("session.updated") => return Ok(()),
                    Some("error") => bail!(
                        "Speech runtime: {}",
                        event["message"]
                            .as_str()
                            .or_else(|| event["error"]["message"].as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| event.to_string())
                    ),
                    _ => {}
                }
            }
            Ok(Message::Close(_)) => {
                bail!("Speech runtime closed during initialization")
            }
            Err(tungstenite::Error::Io(error)) if socket_read_can_wait(error.kind()) => {}
            Err(error) => return Err(error.into()),
            _ => {}
        }
    }
}

// The callback never waits for inference. This sample budget keeps retained
// in-memory audio bounded while the recognizer finalizes a chunk.
struct CapturedAudio {
    samples: Vec<f32>,
    captured: Instant,
}
fn capture_instant(info: &cpal::InputCallbackInfo) -> Instant {
    let time = info.timestamp();
    let now = Instant::now();
    now.checked_sub(time.callback.duration_since(time.capture))
        .unwrap_or(now)
}
fn enqueue_audio(
    sender: &Sender<Result<CapturedAudio, String>>,
    data: Vec<f32>,
    captured: Instant,
    queued: &AtomicUsize,
    budget: usize,
    overflow: &AtomicBool,
) {
    let count = data.len();
    let previous = queued.fetch_add(count, Ordering::Relaxed);
    if previous.saturating_add(count) > budget
        || sender
            .send(Ok(CapturedAudio {
                samples: data,
                captured,
            }))
            .is_err()
    {
        queued.fetch_sub(count, Ordering::Relaxed);
        overflow.store(true, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_device<H: HostTrait>(
    recognition: &Arc<Mutex<Option<(u16, ModelChoice)>>>,
    source: &str,
    output: bool,
    selection: &Arc<DeviceSelection>,
    options: &CaptureOptions,
    stop: &Arc<AtomicBool>,
    muted: &Arc<AtomicBool>,
    retaining: &Arc<AtomicBool>,
    levels: &Arc<Levels>,
    flush_requested: &AtomicU64,
    echo_reference: Option<Arc<echo::Reference>>,
    events: &Sender<AudioEvent>,
    make_host: impl Fn() -> H + Send + 'static,
) -> Result<()> {
    let mut current = *recognition
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut recognizer = current
        .map(|(port, model)| Recognizer::new(port, model))
        .transpose()
        .context("transcription startup")?;
    let (tx, receiver) = mpsc::channel();
    let processed_queued = Arc::new(AtomicUsize::new(0));
    let spool = crate::audio_queue::Spool::new(4 * 1024 * 1024);
    let driver_stop = Arc::new(AtomicBool::new(false));
    let _guard = StopDriver(driver_stop.clone());
    let worker = {
        let source = source.to_owned();
        let selection = selection.clone();
        let options = options.clone();
        let stop = stop.clone();
        let muted = muted.clone();
        let retaining = retaining.clone();
        let levels = levels.clone();
        let queued = processed_queued.clone();
        let events = events.clone();
        thread::spawn(move || {
            let mut failures = 0u32;
            while !stop.load(Ordering::Relaxed) && !driver_stop.load(Ordering::Relaxed) {
                let (generation, selected) = selection.current();
                let result = capture_selected(
                    make_host(),
                    &SystemTime,
                    &source,
                    output,
                    &selected,
                    generation,
                    &selection,
                    &options,
                    &stop,
                    &driver_stop,
                    &muted,
                    &retaining,
                    &levels,
                    &queued,
                    echo_reference.clone(),
                    &tx,
                    &events,
                    &spool,
                );
                if let Err(error) = result {
                    // The ASR consumer can finish before this producer drains. Its
                    // cleanup must not replace the original error with SendError.
                    if stop.load(Ordering::Relaxed) || driver_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    capture_diagnostic(&options, &source, "device", &format!("{error:#}"));
                    if retryable_device_error(&error) {
                        failures = failures.saturating_add(1);
                        let _ = events.send(AudioEvent::Recovering {
                            source: source.clone(),
                            generation,
                            message: format!("Audio device interrupted; reconnecting ({error:#})"),
                        });
                        let deadline = Instant::now() + retry_delay(failures);
                        while Instant::now() < deadline
                            && !stop.load(Ordering::Relaxed)
                            && !driver_stop.load(Ordering::Relaxed)
                            && selection.current().0 == generation
                        {
                            thread::sleep(Duration::from_millis(20));
                        }
                        continue;
                    }
                    let _ = events.send(AudioEvent::Error(format!(
                        "{source}: capture device: {error:#}"
                    )));
                    while !stop.load(Ordering::Relaxed)
                        && !driver_stop.load(Ordering::Relaxed)
                        && selection.current().0 == generation
                    {
                        thread::sleep(Duration::from_millis(20));
                    }
                } else {
                    failures = 0;
                }
            }
        })
    };
    let mut started = Utc::now();
    let mut last_end = 0.;
    let mut first = true;
    let mut flushed_generation = 0;
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let target = *recognition
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if current != target {
                if let Some(mut previous) = recognizer.take() {
                    previous.finish(events, source, started, &mut last_end)?;
                }
                // No paused audio is sent to a newly enabled recognizer.
                for _ in receiver.try_iter() {}
                first = false;
                started = Utc::now();
                last_end = 0.;
                recognizer = target
                    .map(|(port, model)| Recognizer::new(port, model))
                    .transpose()?;
                current = target;
            }
            let requested = flush_requested.load(Ordering::SeqCst);
            if requested > flushed_generation {
                if let Some(recognizer) = &mut recognizer {
                    recognizer.checkpoint(events, source, started, &mut last_end)?;
                }
                events.send(AudioEvent::Flushed {
                    generation: requested,
                    source: source.into(),
                })?;
                flushed_generation = requested;
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(packet) => {
                    if let Some(recognizer) = &mut recognizer {
                        let (port, model) =
                            current.context("Missing transcription configuration")?;
                        apply_device_packet(
                            packet,
                            recognizer,
                            &mut started,
                            &mut last_end,
                            &mut first,
                            port,
                            model,
                            events,
                            source,
                        )?;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    bail!("Audio capture driver stopped unexpectedly")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(recognizer) = &mut recognizer {
                recognizer.poll(events, source, started, &mut last_end)?;
            }
        }
        for packet in &receiver {
            if let Some(recognizer) = &mut recognizer {
                let (port, model) = current.context("Missing transcription configuration")?;
                apply_device_packet(
                    packet,
                    recognizer,
                    &mut started,
                    &mut last_end,
                    &mut first,
                    port,
                    model,
                    events,
                    source,
                )?;
            }
        }
        if let Some(recognizer) = &mut recognizer {
            recognizer.finish(events, source, started, &mut last_end)?;
        }
        Ok(())
    })()
    .context("transcription worker");
    if let Err(error) = &result {
        capture_diagnostic(options, source, "transcription", &format!("{error:#}"));
    }
    // Keep the packet receiver alive while capture drains retained audio. Joining
    // the driver also prevents detached producers from emitting secondary errors.
    finish_capture_driver(result, &_guard.0, receiver, worker)
}

fn finish_capture_driver(
    result: Result<()>,
    driver_stop: &AtomicBool,
    receiver: mpsc::Receiver<DevicePacket>,
    worker: thread::JoinHandle<()>,
) -> Result<()> {
    driver_stop.store(true, Ordering::Relaxed);
    if result.is_err() {
        for _ in receiver {}
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Audio capture driver panicked"))?;
    result
}

fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.saturating_sub(1).min(4))
}
fn retryable_device_error(error: &anyhow::Error) -> bool {
    error.downcast_ref::<cpal::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            cpal::ErrorKind::DeviceBusy
                | cpal::ErrorKind::DeviceNotAvailable
                | cpal::ErrorKind::HostUnavailable
                | cpal::ErrorKind::StreamInvalidated
        )
    })
}
fn benign_device_notification(kind: cpal::ErrorKind) -> bool {
    matches!(
        kind,
        cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied
    )
}

fn capture_diagnostic(options: &CaptureOptions, source: &str, stage: &str, error: &str) {
    static LOCK: Mutex<()> = Mutex::new(());
    capture_diagnostic_with_lock(options, source, stage, error, &LOCK);
}

fn capture_diagnostic_with_lock(
    options: &CaptureOptions,
    source: &str,
    stage: &str,
    error: &str,
    lock: &Mutex<()>,
) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(directory) = &options.audio_directory else {
        return;
    };
    let Ok(_lock) = lock.lock() else {
        return;
    };
    let path = directory.join("capture-diagnostics.jsonl");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = std::fs::rename(&path, path.with_extension("previous.jsonl"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
    {
        let _ = writeln!(
            file,
            "{}",
            json!({"time":Utc::now(),"source":source,"stage":stage,"model":options.model.short_name(),"error":error})
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_device_packet(
    packet: DevicePacket,
    recognizer: &mut Recognizer,
    started: &mut chrono::DateTime<Utc>,
    last: &mut f64,
    first: &mut bool,
    port: u16,
    model: ModelChoice,
    events: &Sender<AudioEvent>,
    source: &str,
) -> Result<()> {
    match packet {
        DevicePacket::Samples(bytes) => {
            recognizer.push(bytes.read()?, events, source, *started)?;
        }
        DevicePacket::Boundary(at) => {
            if !*first {
                recognizer.finish(events, source, *started, last)?;
                *recognizer = Recognizer::new(port, model)?;
            }
            *first = false;
            *started = at;
            *last = 0.;
        }
    }
    Ok(())
}

// CoreAudio overload notifications do not invalidate the stream. Only an
// actual absence of microphone callbacks warrants rebuilding it.
struct CallbackHealth {
    epoch: Instant,
    last_ms: AtomicU64,
    glitches: AtomicU64,
}
impl CallbackHealth {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            last_ms: AtomicU64::new(0),
            glitches: AtomicU64::new(0),
        }
    }
    fn tick(&self) {
        self.last_ms
            .store(self.epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    fn stalled_at(&self, elapsed: Duration, output: bool) -> bool {
        !output
            && (elapsed.as_millis() as u64).saturating_sub(self.last_ms.load(Ordering::Relaxed))
                >= 10_000
    }
}

fn handle_device_error(error: cpal::Error, health: &CallbackHealth, errors: &Sender<cpal::Error>) {
    if error.kind() == cpal::ErrorKind::Xrun {
        // Runs on CoreAudio's realtime thread: no logging, I/O or restart.
        health.glitches.fetch_add(1, Ordering::Relaxed);
    } else if !benign_device_notification(error.kind()) {
        let _ = errors.send(error);
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_selected(
    host: impl HostTrait,
    time: &impl TimeSource,
    source: &str,
    output: bool,
    selected: &str,
    generation: u64,
    selection: &DeviceSelection,
    options: &CaptureOptions,
    stop: &AtomicBool,
    driver_stop: &AtomicBool,
    muted: &Arc<AtomicBool>,
    retaining: &Arc<AtomicBool>,
    levels: &Arc<Levels>,
    shared_queued: &Arc<AtomicUsize>,
    echo_reference: Option<Arc<echo::Reference>>,
    packets: &Sender<DevicePacket>,
    events: &Sender<AudioEvent>,
    spool: &Arc<crate::audio_queue::Spool>,
) -> Result<()> {
    let mut devices = if output {
        host.output_devices()?
    } else {
        host.input_devices()?
    };
    let device = if selected.is_empty() {
        if output {
            host.default_output_device()
        } else {
            host.default_input_device()
        }
    } else {
        devices.find(|d| d.to_string() == selected)
    }
    .ok_or_else(|| cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable))?;
    let config = if output {
        device.default_output_config()?
    } else {
        device.default_input_config()?
    };
    let channels = usize::from(config.channels());
    let rate = config.sample_rate();
    capture_diagnostic(
        options,
        source,
        "device-opened",
        &format!(
            "device={device}; system_default={}; sample_rate={rate}; channels={channels}",
            selected.is_empty()
        ),
    );
    // Finalization can take up to 30 seconds. Bound by audio duration rather
    // than callback count: device buffer sizes vary, and 64 callbacks could
    // overflow during a normal finalization and stop an all-day recording.
    let (sender, receiver) = mpsc::channel::<Result<CapturedAudio, String>>();
    let queued_samples = Arc::new(AtomicUsize::new(0));
    let callback_queued = queued_samples.clone();
    let sample_budget = rate as usize * channels * 35;
    let (error_sender, device_errors) = mpsc::channel();
    let health = Arc::new(CallbackHealth::new());
    let callback_health = health.clone();
    let error_health = health.clone();
    let on_error = move |error| handle_device_error(error, &error_health, &error_sender);
    let overflow = Arc::new(AtomicBool::new(false));
    let callback_overflow = overflow.clone();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |data: &[f32], info| {
                callback_health.tick();
                let captured = capture_instant(info);
                let data = data.to_vec();
                enqueue_audio(
                    &sender,
                    data,
                    captured,
                    &callback_queued,
                    sample_budget,
                    &callback_overflow,
                );
            },
            on_error,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |data: &[i16], info| {
                callback_health.tick();
                let captured = capture_instant(info);
                let data = data.iter().map(|s| f32::from(*s) / 32768.0).collect();
                enqueue_audio(
                    &sender,
                    data,
                    captured,
                    &callback_queued,
                    sample_budget,
                    &callback_overflow,
                );
            },
            on_error,
            None,
        )?,
        format => bail!("Unsupported device sample format {format}"),
    };
    // The stream has created its tap but has not started delivering samples.
    // Fail closed if the OS cannot apply the requested exclusion.
    filter_output(output)?;
    if output && OUTPUT_FILTER.get().is_some() {
        capture_diagnostic(
            options,
            source,
            "audio-exclusion",
            "Spotify excluded from system-audio recording and transcription",
        );
    }
    let (processed_tx, processed_rx) = mpsc::channel::<Result<Vec<u8>, String>>();
    let processed_queued = shared_queued.clone();
    let preprocessor = {
        let queued = queued_samples.clone();
        let processed_queued = processed_queued.clone();
        let overflow = overflow.clone();
        let muted = muted.clone();
        let retaining = retaining.clone();
        let levels = levels.clone();
        let echo_reference = echo_reference.clone();
        let directory = options.audio_directory.clone();
        let source = source.to_owned();
        thread::spawn(move || {
            let result = preprocess_audio(
                receiver,
                &processed_tx,
                &queued,
                &processed_queued,
                &overflow,
                rate,
                channels,
                output,
                &muted,
                &retaining,
                &levels,
                echo_reference.clone(),
                directory,
                &source,
            );
            if let Err(error) = result {
                let _ = processed_tx.send(Err(format!("{error:#}")));
            }
        })
    };
    let receiver = processed_rx;
    stream.play()?;
    packets.send(DevicePacket::Boundary(Utc::now()))?;
    let readiness = DeviceReadiness::new(output, time.now());
    let received = std::cell::Cell::new(output);
    // Output loopback can remain silent (and deliver no callbacks) until sound
    // plays. Successful stream.play + ASR acknowledgement means it is armed.
    if readiness.ready {
        events.send(AudioEvent::DeviceReady {
            source: source.into(),
            generation,
        })?;
        events.send(AudioEvent::Ready)?;
    }

    let forward = |data: Result<Vec<u8>, String>| -> Result<()> {
        let bytes = data.map_err(anyhow::Error::msg)?;
        if !bytes.is_empty() {
            if !received.get() {
                events.send(AudioEvent::DeviceReady {
                    source: source.into(),
                    generation,
                })?;
                events.send(AudioEvent::Ready)?;
                received.set(true);
            }
            processed_queued.fetch_sub(bytes.len(), Ordering::Relaxed);
            packets.send(DevicePacket::Samples(spool.push(bytes)?))?;
        }
        Ok(())
    };
    let forward = forward;
    let mut last_glitch_log = time.now() - Duration::from_secs(1);
    let mut last_route_check = time.now();
    let mut last_filter_check = time.now();
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed)
            && !driver_stop.load(Ordering::Relaxed)
            && selection.current().0 == generation
        {
            if let Ok(error) = device_errors.try_recv() {
                return Err(error.into());
            }
            // Input streams and CoreAudio process taps are pinned to a device.
            // "System default" must be re-resolved after a route change.
            let now = time.now();
            if output
                && now.saturating_duration_since(last_filter_check) >= Duration::from_millis(500)
            {
                filter_output(true)?;
                last_filter_check = now;
            }
            if selected.is_empty()
                && now.saturating_duration_since(last_route_check) >= Duration::from_millis(500)
            {
                last_route_check = now;
                let current = if output {
                    host.default_output_device()
                } else {
                    host.default_input_device()
                };
                if current.as_ref() != Some(&device) {
                    capture_diagnostic(
                        options,
                        source,
                        "default-route-changed",
                        "System default device changed; reopening this source",
                    );
                    return Err(cpal::Error::with_message(
                        cpal::ErrorKind::DeviceNotAvailable,
                        "System default device changed; reconnecting capture",
                    )
                    .into());
                }
            }
            if time.now().saturating_duration_since(last_glitch_log) >= Duration::from_secs(1) {
                let glitches = health.glitches.swap(0, Ordering::Relaxed);
                if glitches > 0 {
                    capture_diagnostic(
                        options,
                        source,
                        "device-glitch",
                        &format!(
                            "{glitches} CoreAudio overload notification(s); capture continues"
                        ),
                    );
                    last_glitch_log = time.now();
                }
            }
            if (!received.get() && readiness.timed_out(time.now()))
                || health.stalled_at(time.now().saturating_duration_since(health.epoch), output)
            {
                return Err(cpal::Error::with_message(
                    cpal::ErrorKind::DeviceNotAvailable,
                    "Microphone stopped delivering callbacks for 10 seconds",
                )
                .into());
            }
            if overflow.load(Ordering::Relaxed) {
                bail!(
                    "Audio buffer overflow in preprocessing (raw queue {:.1}s, processing queue {:.1}s)",
                    queued_samples.load(Ordering::Relaxed) as f64
                        / (rate as usize * channels).max(1) as f64,
                    processed_queued.load(Ordering::Relaxed) as f64 / 32_000.
                );
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(data) => forward(data)?,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("Audio preprocessing stopped before capture ended")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        Ok(())
    })();
    drop(stream);
    // Close just this device, preserving every queued frame and raw recording.
    // The other device and the ASR runtime continue running.
    for data in receiver {
        let _ = forward(data);
    }
    preprocessor
        .join()
        .map_err(|_| anyhow::anyhow!("Audio preprocessing panicked"))?;
    result
}

#[allow(clippy::too_many_arguments)]
fn preprocess_audio(
    receiver: mpsc::Receiver<Result<CapturedAudio, String>>,
    sender: &Sender<Result<Vec<u8>, String>>,
    queued: &AtomicUsize,
    processed_queued: &AtomicUsize,
    overflow: &AtomicBool,
    rate: u32,
    channels: usize,
    output: bool,
    muted: &AtomicBool,
    retaining: &AtomicBool,
    levels: &Levels,
    reference: Option<Arc<echo::Reference>>,
    directory: Option<PathBuf>,
    source: &str,
) -> Result<()> {
    let mut converter = Resampler::new(rate, channels);
    let mut retained = AudioRetention {
        directory,
        source: source.into(),
        writer: None,
    };
    let mut cleaner = (!output && reference.is_some()).then(echo::Cleaner::default);
    let mut next_time: Option<i64> = None;
    let send = |samples: &[f32]| -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        levels.update(output, samples);
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|sample| ((sample.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
            .collect();
        let count = bytes.len();
        let previous = processed_queued.fetch_add(count, Ordering::Relaxed);
        if previous.saturating_add(count) > echo::RATE * 2 * 35 || sender.send(Ok(bytes)).is_err() {
            processed_queued.fetch_sub(count, Ordering::Relaxed);
            overflow.store(true, Ordering::Relaxed);
            bail!("Processed audio buffer overflow; capture stopped to avoid silent data loss");
        }
        Ok(())
    };
    for packet in receiver {
        let mut packet = packet.map_err(anyhow::Error::msg)?;
        queued.fetch_sub(packet.samples.len(), Ordering::Relaxed);
        let captured = packet.captured;
        if !output && muted.load(Ordering::Relaxed) {
            packet.samples.fill(0.);
        }
        let bytes = converter.convert(&packet.samples);
        // Retention deliberately precedes echo processing. Original source
        // audio remains recoverable even when recognition/filtering changes.
        retained.write(&bytes, retaining.load(Ordering::Relaxed))?;
        let raw: Vec<f32> = bytes
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.)
            .collect();
        let measured = reference
            .as_ref()
            .map(|reference| reference.position(captured))
            .unwrap_or(0);
        let time = next_time
            .filter(|next| (measured - next).abs() < echo::RATE as i64 / 10)
            .unwrap_or(measured);
        next_time = Some(time + raw.len() as i64);
        if let Some(reference) = &reference {
            if output {
                reference.push(time, raw.clone())?;
            }
            if let Some(cleaner) = &mut cleaner {
                send(&cleaner.push(time, &raw, reference)?)?;
                continue;
            }
        }
        send(&raw)?;
    }
    if let Some(cleaner) = &mut cleaner {
        send(&cleaner.finish(reference.as_deref().context("Missing echo reference")?)?)?;
    }
    retained.finish()
}

struct AudioRetention {
    directory: Option<PathBuf>,
    source: String,
    writer: Option<crate::audio_archive::OpusWriter<std::fs::File>>,
}
impl AudioRetention {
    fn write(&mut self, bytes: &[u8], enabled: bool) -> Result<()> {
        if !enabled {
            return self.finish();
        }
        if self.writer.is_none()
            && let Some(directory) = &self.directory
        {
            std::fs::create_dir_all(directory)?;
            let name = format!(
                "{}-{}-{}.opus",
                Utc::now().format("%Y-%m-%d_%H-%M-%S"),
                self.source.replace(' ', "-"),
                Uuid::new_v4()
            );
            self.writer = Some(crate::audio_archive::OpusWriter::new(
                std::fs::File::create(directory.join(name))?,
            )?);
        }
        if let Some(writer) = &mut self.writer {
            writer.write_pcm(bytes)?;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        if let Some(mut writer) = self.writer.take() {
            writer.finish()?;
        }
        Ok(())
    }
}

pub struct Resampler {
    rate: u32,
    channels: usize,
    phase: u64,
}
impl Resampler {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self {
            rate,
            channels,
            phase: 0,
        }
    }
    pub fn convert(&mut self, data: &[f32]) -> Vec<u8> {
        let mut result = Vec::new();
        for frame in data.chunks_exact(self.channels.max(1)) {
            self.phase += 16000;
            while self.phase >= u64::from(self.rate) {
                self.phase -= u64::from(self.rate);
                let mono = frame.iter().sum::<f32>() / self.channels.max(1) as f32;
                result.extend_from_slice(&((mono.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
        }
        result
    }
}
#[cfg(test)]
fn drain(
    socket: &mut WebSocket<TcpStream>,
    events: &Sender<AudioEvent>,
    source: &str,
    started: chrono::DateTime<Utc>,
    last_end: &mut f64,
) -> Result<bool> {
    drain_until(socket, events, source, started, last_end, &mut 0., None)
}
fn drain_until<S: std::io::Read + std::io::Write>(
    socket: &mut WebSocket<S>,
    events: &Sender<AudioEvent>,
    source: &str,
    started: chrono::DateTime<Utc>,
    last_end: &mut f64,
    finalized_audio: &mut f64,
    pending_end: Option<f64>,
) -> Result<bool> {
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let value: Value = serde_json::from_str(&text)?;
                let kind = value["type"].as_str().unwrap_or("");
                if kind == "error" {
                    bail!(
                        "Speech runtime: {}",
                        value["message"]
                            .as_str()
                            .or_else(|| value["error"]["message"].as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string())
                    );
                }
                if kind == "conversation.item.input_audio_transcription.delta" {
                    if let Some(delta) = value["delta"].as_str().filter(|text| !text.is_empty()) {
                        events.send(AudioEvent::Partial {
                            source: source.into(),
                            start: started
                                + ChronoDuration::milliseconds((*last_end * 1000.) as i64),
                            delta: delta.into(),
                        })?;
                    }
                }
                if kind.ends_with(".completed") {
                    if let Some(processed) = value["audio_processed"]
                        .as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.)
                    {
                        *finalized_audio = finalized_audio.max(processed);
                    }
                    let text = value["transcript"]
                        .as_str()
                        .or_else(|| value["text"].as_str())
                        .unwrap_or("")
                        .trim();
                    if !text.is_empty() {
                        let words = value["words"].as_array();
                        let start = words
                            .and_then(|w| w.first())
                            .and_then(|w| w["start"].as_f64())
                            .unwrap_or(*last_end);
                        let end = words
                            .and_then(|w| w.last())
                            .and_then(|w| w["end"].as_f64())
                            .unwrap_or_else(|| {
                                (Utc::now() - started).num_milliseconds() as f64 / 1000.0
                            });
                        *last_end = end;
                        events.send(AudioEvent::Transcript(Segment {
                            id: Uuid::new_v4(),
                            source: source.into(),
                            start: started + ChronoDuration::milliseconds((start * 1000.0) as i64),
                            end: started + ChronoDuration::milliseconds((end * 1000.0) as i64),
                            text: text.into(),
                        }))?;
                    }
                }
                // A completed event covering all submitted audio is sufficient.
                // Earlier endpointed utterances must not truncate pending audio.
                if kind.ends_with(".completed")
                    && pending_end.is_some_and(|end| {
                        value["audio_processed"]
                            .as_f64()
                            .is_some_and(|processed| processed + 1. / 16000. >= end)
                    })
                {
                    return Ok(true);
                }
                if kind == "input_audio_buffer.committed" {
                    return Ok(true);
                }
            }
            Ok(Message::Close(_)) => return Err(tungstenite::Error::ConnectionClosed.into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if socket_read_can_wait(error.kind()) => {
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

// Polling a live stream must never wait for the next token. Device packets can
// arrive every 2–10 ms; a timed blocking read on each packet throttles capture.
fn drain_available(
    socket: &mut WebSocket<TcpStream>,
    events: &Sender<AudioEvent>,
    source: &str,
    started: chrono::DateTime<Utc>,
    last_end: &mut f64,
    finalized_audio: &mut f64,
) -> Result<bool> {
    socket.get_mut().set_nonblocking(true)?;
    let result = drain_until(
        socket,
        events,
        source,
        started,
        last_end,
        finalized_audio,
        None,
    );
    socket.get_mut().set_nonblocking(false)?;
    result
}

/// Feeds a real WAV, paced at wall-clock speed, through the same WebSocket and finalizer
/// as device capture. This exercises real local inference without opening a microphone.
pub fn stream_wav(port: u16, path: &Path, events: Sender<AudioEvent>) -> Result<()> {
    stream_wav_with_model(port, path, ModelChoice::Nemotron, events)
}
pub fn stream_wav_with_model(
    port: u16,
    path: &Path,
    model: ModelChoice,
    events: Sender<AudioEvent>,
) -> Result<()> {
    stream_wav_with_levels(port, path, model, events, None)
}
pub fn stream_wav_with_levels(
    port: u16,
    path: &Path,
    model: ModelChoice,
    events: Sender<AudioEvent>,
    levels: Option<Arc<Levels>>,
) -> Result<()> {
    stream_wav_in_chunks(port, path, model, events, levels, 100)
}
fn stream_wav_in_chunks(
    port: u16,
    path: &Path,
    model: ModelChoice,
    events: Sender<AudioEvent>,
    levels: Option<Arc<Levels>>,
    packet_ms: usize,
) -> Result<()> {
    let mut recognizer = Recognizer::new(port, model)?;
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        bail!("E2E fixture must be PCM16 WAV");
    }
    let samples = reader
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut converter = Resampler::new(spec.sample_rate, usize::from(spec.channels));
    let started = Utc::now();
    let clock = Instant::now();
    let mut last_end = 0.0;
    let frames = (spec.sample_rate as usize * packet_ms / 1000).max(1) * usize::from(spec.channels);
    events.send(AudioEvent::Ready)?;
    for (index, chunk) in samples.chunks(frames).enumerate() {
        let data: Vec<_> = chunk.iter().map(|s| f32::from(*s) / 32768.0).collect();
        if let Some(levels) = &levels {
            levels.update(false, &data);
        }
        recognizer.push(converter.convert(&data), &events, "microphone", started)?;
        recognizer.poll(&events, "microphone", started, &mut last_end)?;
        if let Some(delay) = Duration::from_secs_f64(
            (index + 1) as f64 * frames as f64
                / (spec.sample_rate as f64 * f64::from(spec.channels)),
        )
        .checked_sub(clock.elapsed())
        {
            thread::sleep(delay);
        }
    }
    recognizer.finish(&events, "microphone", started, &mut last_end)
}

// PCM16 mono at 16 kHz: one bounded 100 ms network packet.
const LIVE_PACKET_BYTES: usize = 16000 * 2 / 10;

struct LiveNemo {
    socket: WebSocket<TcpStream>,
    port: u16,
    offset: f64,
    frames: usize,
    silence: usize,
    voiced: bool,
    last_end: f64,
    replay: Vec<u8>,
    pending: Vec<u8>,
    finalized_audio: f64,
    heartbeat: Instant,
}
enum Recognizer {
    Nemotron(Box<LiveNemo>),
    Buffered {
        bytes: Vec<u8>,
        offset: f64,
        model: ModelChoice,
        port: u16,
    },
}
fn should_finalize(frames: usize, voiced: bool, silence: usize) -> bool {
    frames >= 16000 * 24 || (voiced && silence >= 16000 * 2)
}
impl Recognizer {
    fn new(port: u16, choice: ModelChoice) -> Result<Self> {
        Ok(match choice {
            ModelChoice::Nemotron => Self::Nemotron(Box::new(LiveNemo {
                socket: connect(port)?,
                port,
                offset: 0.0,
                frames: 0,
                silence: 0,
                voiced: false,
                last_end: 0.0,
                replay: vec![],
                pending: vec![],
                finalized_audio: 0.,
                heartbeat: Instant::now(),
            })),
            ModelChoice::Whisper | ModelChoice::Parakeet => {
                if choice == ModelChoice::Parakeet {
                    wait_for_http_ready(port)?;
                }
                Self::Buffered {
                    bytes: vec![],
                    offset: 0.,
                    model: choice,
                    port,
                }
            }
        })
    }
    fn push(
        &mut self,
        bytes: Vec<u8>,
        events: &Sender<AudioEvent>,
        source: &str,
        started: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let mut checkpoint = false;
        match self {
            Self::Nemotron(live) => {
                let frames = bytes.len() / 2;
                let energy = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|sample| f64::from(i16::from_le_bytes(*sample)).abs())
                    .sum::<f64>()
                    / frames.max(1) as f64;
                if energy > 180.0 {
                    live.voiced = true;
                    live.silence = 0;
                } else {
                    live.silence += frames;
                }
                live.frames += frames;
                live.replay.extend_from_slice(&bytes);
                live.pending.extend_from_slice(&bytes);
                // Tiny device callbacks otherwise flood the runtime with small
                // WebSocket frames and build a growing processing backlog.
                if live.pending.len() >= LIVE_PACKET_BYTES {
                    live.flush_pending(events, source)?;
                }
                checkpoint = should_finalize(live.frames, live.voiced, live.silence);
            }
            Self::Buffered {
                bytes: buffer,
                offset,
                model,
                port,
            } => {
                buffer.extend(bytes);
                if buffer.len() >= 16000 * 2 * 12 {
                    buffered_chunk(*model, *port, buffer, offset, events, source, started)?;
                }
            }
        }
        if checkpoint {
            let mut last = 0.0;
            self.checkpoint(events, source, started, &mut last)?;
        }
        Ok(())
    }
    fn poll(
        &mut self,
        events: &Sender<AudioEvent>,
        source: &str,
        started: chrono::DateTime<Utc>,
        _last: &mut f64,
    ) -> Result<()> {
        if let Self::Nemotron(live) = self {
            let base = started + ChronoDuration::milliseconds((live.offset * 1000.0) as i64);
            let result = (|| -> Result<()> {
                if live.heartbeat.elapsed() >= Duration::from_secs(5) {
                    live.socket.send(Message::Ping(vec![].into()))?;
                    live.heartbeat = Instant::now();
                }
                drain_available(
                    &mut live.socket,
                    events,
                    source,
                    base,
                    &mut live.last_end,
                    &mut live.finalized_audio,
                )?;
                Ok(())
            })();
            if let Err(error) = result {
                live.recover(error, events, source)?;
            }
        }
        Ok(())
    }
    fn checkpoint(
        &mut self,
        events: &Sender<AudioEvent>,
        source: &str,
        started: chrono::DateTime<Utc>,
        last: &mut f64,
    ) -> Result<()> {
        self.finish(events, source, started, last)?;
        if let Self::Nemotron(live) = self {
            live.offset += live.frames as f64 / 16000.0;
            live.frames = 0;
            live.voiced = false;
            live.silence = 0;
            live.last_end = 0.0;
            live.finalized_audio = 0.;
            live.replay.clear();
            match connect_with_timeout(live.port, Duration::from_secs(5)) {
                Ok(socket) => live.socket = socket,
                Err(error) => live.recover(error, events, source)?,
            }
            live.heartbeat = Instant::now();
        }
        Ok(())
    }
    fn finish(
        &mut self,
        events: &Sender<AudioEvent>,
        source: &str,
        started: chrono::DateTime<Utc>,
        _last: &mut f64,
    ) -> Result<()> {
        self.finish_with_timeout(events, source, started, Duration::from_secs(30))
    }
    fn finish_with_timeout(
        &mut self,
        events: &Sender<AudioEvent>,
        source: &str,
        started: chrono::DateTime<Utc>,
        timeout: Duration,
    ) -> Result<()> {
        match self {
            Self::Nemotron(live) => {
                live.flush_pending(events, source)?;
                if live.frames == 0
                    || live.finalized_audio + 1. / 16000. >= live.frames as f64 / 16000.
                {
                    return Ok(());
                }
                let mut attempts = 0;
                loop {
                    let result = (|| -> Result<()> {
                        live.socket.send(Message::Text(
                            json!({"type":"input_audio_buffer.commit"})
                                .to_string()
                                .into(),
                        ))?;
                        let until = Instant::now() + timeout;
                        let base =
                            started + ChronoDuration::milliseconds((live.offset * 1000.0) as i64);
                        while Instant::now() < until {
                            if drain_until(
                                &mut live.socket,
                                events,
                                source,
                                base,
                                &mut live.last_end,
                                &mut live.finalized_audio,
                                Some(live.frames as f64 / 16000.),
                            )? {
                                return Ok(());
                            }
                        }
                        Err(FinalAudioTimeout.into())
                    })();
                    match result {
                        Ok(()) => return Ok(()),
                        Err(error) if attempts < 2 && transient_transport_error(&error) => {
                            attempts += 1;
                            live.recover(error, events, source)?;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Self::Buffered {
                bytes,
                offset,
                model,
                port,
            } => buffered_chunk(*model, *port, bytes, offset, events, source, started),
        }
    }
}

#[derive(Debug)]
struct FinalAudioTimeout;
impl std::fmt::Display for FinalAudioTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Speech runtime timed out waiting for the final utterance")
    }
}
impl std::error::Error for FinalAudioTimeout {}

fn transient_transport_error(error: &anyhow::Error) -> bool {
    error.is::<FinalAudioTimeout>()
        || error
            .downcast_ref::<tungstenite::Error>()
            .is_some_and(|error| {
                matches!(
                    error,
                    tungstenite::Error::Io(_)
                        | tungstenite::Error::ConnectionClosed
                        | tungstenite::Error::AlreadyClosed
                        | tungstenite::Error::Protocol(
                            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                        )
                )
            })
}
impl LiveNemo {
    fn flush_pending(&mut self, events: &Sender<AudioEvent>, source: &str) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.pending);
        if let Err(error) = self.socket.send(Message::Binary(bytes.into())) {
            self.recover(error.into(), events, source)?;
        }
        Ok(())
    }
    fn recover(
        &mut self,
        error: anyhow::Error,
        events: &Sender<AudioEvent>,
        source: &str,
    ) -> Result<()> {
        self.recover_with(error, events, source, &SystemTime, connect_with_timeout)
    }
    fn recover_with(
        &mut self,
        error: anyhow::Error,
        events: &Sender<AudioEvent>,
        source: &str,
        time: &impl TimeSource,
        mut connect: impl FnMut(u16, Duration) -> Result<WebSocket<TcpStream>>,
    ) -> Result<()> {
        if !transient_transport_error(&error) {
            return Err(error);
        }
        events.send(AudioEvent::TranscriptionConnection {
            source: source.into(),
            recovering: true,
        })?;
        // Rebase only past completed words already delivered to storage. Keep
        // unfinished audio, including a packet whose socket write failed.
        let delivered =
            ((self.last_end.max(self.finalized_audio) * 16000.).floor() as usize).min(self.frames);
        self.replay.drain(..delivered * 2);
        self.frames -= delivered;
        self.offset += delivered as f64 / 16000.;
        self.last_end = 0.;
        self.finalized_audio = 0.;
        let mut last = error;
        for attempt in 0..3 {
            let result = (|| -> Result<()> {
                let mut socket = connect(self.port, Duration::from_secs(5))?;
                for chunk in self.replay.chunks(LIVE_PACKET_BYTES) {
                    socket.send(Message::Binary(chunk.to_vec().into()))?;
                }
                self.socket = socket;
                // Replay already includes bytes held for the next live batch.
                self.pending.clear();
                self.heartbeat = time.now();
                Ok(())
            })();
            match result {
                Ok(()) => {
                    events.send(AudioEvent::TranscriptionConnection {
                        source: source.into(),
                        recovering: false,
                    })?;
                    return Ok(());
                }
                Err(error) => last = error,
            }
            if attempt < 2 {
                time.sleep(Duration::from_millis(200 * (attempt + 1)));
            }
        }
        Err(last.context("Transcription reconnect failed; original audio is retained"))
    }
}

fn wait_for_http_ready(port: u16) -> Result<()> {
    wait_for_http_ready_with(port, &SystemTime, |command| command.output())
}
fn wait_for_http_ready_with(
    port: u16,
    time: &impl TimeSource,
    mut execute: impl FnMut(&mut Command) -> std::io::Result<std::process::Output>,
) -> Result<()> {
    let until = time.now() + Duration::from_secs(90);
    loop {
        let response = execute(
            Command::new("/usr/bin/curl")
                .args([
                    "--silent",
                    "--show-error",
                    "--fail-with-body",
                    "--max-time",
                    "2",
                ])
                .arg(format!("http://127.0.0.1:{port}/ready")),
        )?;
        if response.status.success()
            && serde_json::from_slice::<Value>(&response.stdout)
                .ok()
                .is_some_and(|value| value["ready"] == true || value["status"] == "ok")
        {
            return Ok(());
        }
        if time.now() >= until {
            bail!(
                "Local Parakeet runtime did not become ready: {}",
                String::from_utf8_lossy(&response.stderr)
            );
        }
        time.sleep(Duration::from_millis(200));
    }
}
fn buffered_chunk(
    model_choice: ModelChoice,
    port: u16,
    bytes: &mut Vec<u8>,
    offset: &mut f64,
    events: &Sender<AudioEvent>,
    source: &str,
    started: chrono::DateTime<Utc>,
) -> Result<()> {
    buffered_chunk_with(
        model_choice,
        port,
        bytes,
        offset,
        events,
        source,
        started,
        |command| command.output(),
    )
}
#[allow(clippy::too_many_arguments)]
fn buffered_chunk_with(
    model_choice: ModelChoice,
    port: u16,
    bytes: &mut Vec<u8>,
    offset: &mut f64,
    events: &Sender<AudioEvent>,
    source: &str,
    started: chrono::DateTime<Utc>,
    mut execute: impl FnMut(&mut Command) -> std::io::Result<std::process::Output>,
) -> Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let temporary = tempfile::tempdir()?;
    let input = temporary.path().join("chunk.wav");
    let mut writer = hound::WavWriter::create(
        &input,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in bytes.as_chunks::<2>().0 {
        writer.write_sample(i16::from_le_bytes([sample[0], sample[1]]))?;
    }
    writer.finalize()?;
    let text = if model_choice == ModelChoice::Parakeet {
        let output = execute(
            Command::new("/usr/bin/curl")
                .args([
                    "--silent",
                    "--show-error",
                    "--fail-with-body",
                    "--connect-timeout",
                    "2",
                    "--max-time",
                    "45",
                ])
                .arg(format!("http://127.0.0.1:{port}/v1/audio/transcriptions"))
                .args(["-F", "response_format=json", "-F"])
                .arg(format!("file=@{}", input.display())),
        )?;
        if !output.status.success() {
            bail!(
                "Parakeet transcription failed: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let response: Value = serde_json::from_slice(&output.stdout)
            .context("Invalid Parakeet transcription response")?;
        response["text"]
            .as_str()
            .context("Parakeet returned no transcript field")?
            .trim()
            .to_owned()
    } else {
        let home = std::env::var("HOME")?;
        let model = PathBuf::from(home)
            .join("Library/Application Support/team-up/models")
            .join(ModelChoice::Whisper.model_file());
        let output = execute(
            Command::new("/opt/homebrew/bin/whisper-cli")
                .arg("-m")
                .arg(model)
                .arg("-f")
                .arg(input)
                .args(["-l", "auto", "-nt", "-np"]),
        )?;
        if !output.status.success() {
            bail!(
                "Whisper transcription failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        String::from_utf8(output.stdout)?.trim().to_owned()
    };
    let end = *offset + bytes.len() as f64 / 32000.0;
    if !text.is_empty() {
        events.send(AudioEvent::Transcript(Segment {
            id: Uuid::new_v4(),
            source: source.into(),
            start: started + ChronoDuration::milliseconds((*offset * 1000.0) as i64),
            end: started + ChronoDuration::milliseconds((end * 1000.0) as i64),
            text,
        }))?;
    }
    bytes.clear();
    *offset = end;
    Ok(())
}

#[cfg(test)]
mod queue_tests {
    #[test]
    #[ignore = "requires installed local Nemotron model; no audio devices are opened"]
    fn real_nemotron_two_idle_connections_then_fixture_transcription() -> anyhow::Result<()> {
        use super::*;
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let local = manifest.join("fixtures/asr/spoken.wav");
        let fixture = if local.is_file() {
            local
        } else {
            manifest.join("../../fixtures/asr/spoken.wav")
        };
        anyhow::ensure!(fixture.is_file(), "Missing fixture: {}", fixture.display());
        let logs = tempfile::tempdir()?;
        let result = (|| -> Result<()> {
            let runtime =
                Runtime::start_with_model_logged(ModelChoice::Nemotron, Some(logs.path()))?;
            let mut sources = [
                Recognizer::new(runtime.port, ModelChoice::Nemotron)?,
                Recognizer::new(runtime.port, ModelChoice::Nemotron)?,
            ];
            let (tx, _rx) = mpsc::channel();
            let start = Utc::now();
            let until = Instant::now() + Duration::from_secs(35);
            while Instant::now() < until {
                for source in &mut sources {
                    source.poll(&tx, "idle", start, &mut 0.)?;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let workers: Vec<_> = sources
                .into_iter()
                .enumerate()
                .map(|(index, mut recognizer)| {
                    let fixture = fixture.clone();
                    thread::spawn(move || -> Result<()> {
                        let mut reader = hound::WavReader::open(&fixture)?;
                        let spec = reader.spec();
                        let input = reader
                            .samples::<i16>()
                            .collect::<std::result::Result<Vec<_>, _>>()?;
                        let samples: Vec<f32> = input
                            .into_iter()
                            .map(|value| value as f32 / 32768.)
                            .collect();
                        let bytes = Resampler::new(spec.sample_rate, usize::from(spec.channels))
                            .convert(&samples);
                        let (tx, rx) = mpsc::channel();
                        for chunk in bytes.chunks(3200) {
                            recognizer.push(
                                chunk.to_vec(),
                                &tx,
                                &format!("source-{index}"),
                                start,
                            )?;
                            recognizer.poll(&tx, &format!("source-{index}"), start, &mut 0.)?;
                        }
                        recognizer.finish(&tx, &format!("source-{index}"), start, &mut 0.)?;
                        let text = rx
                            .try_iter()
                            .filter_map(|event| {
                                if let AudioEvent::Transcript(segment) = event {
                                    Some(segment.text)
                                } else {
                                    None
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        anyhow::ensure!(
                            text.to_lowercase().contains("meeting"),
                            "Fixture transcription missing for source {index}: {text}"
                        );
                        Ok(())
                    })
                })
                .collect();
            for worker in workers {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("ASR fixture worker panicked"))??;
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                Err(error.context(format!("Runtime diagnostics: {}", logs.keep().display())))
            }
        }
    }
    fn reset_server(
        completed_before_reset: bool,
    ) -> anyhow::Result<(u16, std::thread::JoinHandle<anyhow::Result<Vec<u8>>>)> {
        use super::*;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let worker = thread::spawn(move || -> Result<Vec<u8>> {
            let accept = || -> Result<_> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut socket = tungstenite::accept(stream)?;
                socket.read()?;
                socket.send(Message::Text(
                    json!({"type":"session.updated"}).to_string().into(),
                ))?;
                Ok(socket)
            };
            let mut first = accept()?;
            assert!(matches!(first.read()?, Message::Binary(_)));
            if completed_before_reset {
                first.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Already saved","words":[{"start":0.,"end":0.05}]}).to_string().into()))?;
            } else {
                assert!(matches!(first.read()?, Message::Text(_)));
            }
            // Drop transport without a WebSocket close handshake, exactly as reported.
            drop(first);
            let mut second = accept()?;
            let mut replay = vec![];
            loop {
                match second.read()? {
                    Message::Binary(bytes) => replay.extend(bytes),
                    Message::Text(text) if text.contains("input_audio_buffer.commit") => {
                        second.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Recovered words","words":[{"start":0.,"end":0.05}]}).to_string().into()))?;
                        second.send(Message::Text(
                            json!({"type":"input_audio_buffer.committed"})
                                .to_string()
                                .into(),
                        ))?;
                        return Ok(replay);
                    }
                    _ => {}
                }
            }
        });
        Ok((port, worker))
    }

    #[test]
    fn transport_reset_replays_only_unfinished_audio_with_original_timestamps() -> Result<()> {
        use super::*;
        let (port, server) = reset_server(true)?;
        let (tx, rx) = mpsc::channel();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        let start = Utc::now();
        let bytes = [vec![1; 1600], vec![2; 1600]].concat();
        recognizer.push(bytes, &tx, "system audio", start)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut received = vec![];
        while Instant::now() < deadline {
            recognizer.poll(&tx, "system audio", start, &mut 0.)?;
            received.extend(rx.try_iter());
            if received.iter().any(|event| {
                matches!(
                    event,
                    AudioEvent::TranscriptionConnection {
                        recovering: false,
                        ..
                    }
                )
            }) {
                break;
            }
        }
        recognizer.finish(&tx, "system audio", start, &mut 0.)?;
        received.extend(rx.try_iter());
        let replay = server.join().unwrap()?;
        assert_eq!(replay, vec![2; 1600]);
        let segments: Vec<_> = received
            .into_iter()
            .filter_map(|event| {
                if let AudioEvent::Transcript(segment) = event {
                    Some(segment)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "Already saved");
        assert_eq!(segments[1].text, "Recovered words");
        assert_eq!(segments[1].start, start + ChronoDuration::milliseconds(50));
        Ok(())
    }

    #[test]
    fn reset_during_final_commit_recovers_all_unacknowledged_audio() -> Result<()> {
        use super::*;
        let (port, server) = reset_server(false)?;
        let (tx, rx) = mpsc::channel();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        let start = Utc::now();
        recognizer.push(vec![3; 3200], &tx, "microphone", start)?;
        recognizer.finish(&tx, "microphone", start, &mut 0.)?;
        assert_eq!(server.join().unwrap()?, vec![3; 3200]);
        assert_eq!(
            rx.try_iter()
                .filter(|event| matches!(event, AudioEvent::Transcript(_)))
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn idle_stream_sends_keepalive_without_inventing_audio() -> Result<()> {
        use super::*;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(stream)?;
            socket.read()?;
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            assert!(matches!(socket.read()?, Message::Ping(_)));
            socket.flush()?;
            thread::sleep(Duration::from_millis(50));
            Ok(())
        });
        let (tx, _) = mpsc::channel();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        if let Recognizer::Nemotron(live) = &mut recognizer {
            live.heartbeat -= Duration::from_secs(6);
        }
        recognizer.poll(&tx, "system audio", Utc::now(), &mut 0.)?;
        server.join().unwrap()?;
        Ok(())
    }
    #[test]
    fn overload_keeps_the_stream_alive_but_a_stalled_microphone_reconnects() {
        let health = CallbackHealth::new();
        let (tx, rx) = mpsc::channel();
        for _ in 0..1000 {
            handle_device_error(cpal::Error::new(cpal::ErrorKind::Xrun), &health, &tx);
        }
        assert_eq!(health.glitches.load(Ordering::Relaxed), 1000);
        assert!(
            rx.try_recv().is_err(),
            "an overload must not tear down capture"
        );
        health.last_ms.store(12_000, Ordering::Relaxed);
        assert!(!health.stalled_at(Duration::from_secs(21), false));
        assert!(health.stalled_at(Duration::from_secs(22), false));
        assert!(
            !health.stalled_at(Duration::from_secs(60), true),
            "silent loopback is normal"
        );
        handle_device_error(
            cpal::Error::new(cpal::ErrorKind::StreamInvalidated),
            &health,
            &tx,
        );
        assert!(retryable_device_error(&anyhow::Error::new(
            rx.try_recv().unwrap()
        )));
    }

    #[test]
    fn missing_final_retries_and_stops_as_soon_as_the_utterance_arrives() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let worker = thread::spawn(move || -> Result<Vec<u8>> {
            let accept = || -> Result<_> {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(3)))?;
                let mut socket = tungstenite::accept(stream)?;
                socket.read()?;
                socket.send(Message::Text(
                    json!({"type":"session.updated"}).to_string().into(),
                ))?;
                Ok(socket)
            };
            let mut first = accept()?;
            assert!(matches!(first.read()?, Message::Binary(_)));
            assert!(matches!(first.read()?, Message::Text(_))); // Commit, no response.
            let mut second = accept()?;
            let mut replay = vec![];
            loop {
                match second.read()? {
                    Message::Binary(bytes) => replay.extend_from_slice(&bytes),
                    Message::Text(text) if text.contains("input_audio_buffer.commit") => break,
                    _ => {}
                }
            }
            second.send(Message::Text(
                json!({
                    "type":"conversation.item.input_audio_transcription.completed",
                    "transcript":"Recovered once", "audio_processed":0.1,
                    "words":[{"start":0.,"end":0.1}]
                })
                .to_string()
                .into(),
            ))?;
            // Deliberately omit the secondary commit acknowledgement and keep
            // the socket open. Receiving the utterance must end recovery now.
            second
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(1)))?;
            assert!(!matches!(
                second.read(),
                Ok(Message::Text(_)) | Ok(Message::Binary(_))
            ));
            Ok(replay)
        });
        let (tx, rx) = mpsc::channel();
        let start = Utc::now();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        recognizer.push(vec![1; 3200], &tx, "microphone", start)?;
        recognizer.finish_with_timeout(&tx, "microphone", start, Duration::from_millis(60))?;
        drop(recognizer);
        assert_eq!(worker.join().unwrap()?, vec![1; 3200]);
        let completed = rx
            .try_iter()
            .filter(|e| matches!(e, AudioEvent::Transcript(_)))
            .count();
        assert_eq!(completed, 1);
        Ok(())
    }

    #[test]
    fn received_final_does_not_need_a_commit_or_replay() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut socket = tungstenite::accept(stream)?;
            socket.read()?;
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            socket.read()?;
            socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed", "transcript":"Already arrived", "audio_processed":0.1,"words":[{"start":0.,"end":0.08}]}).to_string().into()))?;
            done_rx.recv_timeout(Duration::from_secs(3))?;
            assert!(!matches!(
                socket.read(),
                Ok(Message::Text(_)) | Ok(Message::Binary(_))
            ));
            Ok(())
        });
        let (tx, rx) = mpsc::channel();
        let start = Utc::now();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        recognizer.push(vec![1; 3200], &tx, "microphone", start)?;
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            recognizer.poll(&tx, "microphone", start, &mut 0.)?;
            if rx
                .try_iter()
                .any(|e| matches!(e, AudioEvent::Transcript(_)))
            {
                break;
            }
            anyhow::ensure!(Instant::now() < until, "Final utterance missing");
            thread::sleep(Duration::from_millis(1));
        }
        recognizer.finish_with_timeout(&tx, "microphone", start, Duration::from_millis(60))?;
        done_tx.send(())?;
        drop(recognizer);
        worker.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn route_notifications_keep_capture_alive_and_only_transient_errors_retry() {
        use super::*;
        assert!(benign_device_notification(cpal::ErrorKind::DeviceChanged));
        assert!(benign_device_notification(cpal::ErrorKind::RealtimeDenied));
        assert!(!benign_device_notification(
            cpal::ErrorKind::StreamInvalidated
        ));
        for kind in [
            cpal::ErrorKind::DeviceBusy,
            cpal::ErrorKind::DeviceNotAvailable,
            cpal::ErrorKind::HostUnavailable,
            cpal::ErrorKind::StreamInvalidated,
        ] {
            assert!(retryable_device_error(&anyhow::Error::new(
                cpal::Error::new(kind)
            )));
        }
        assert!(!retryable_device_error(&anyhow::Error::new(
            cpal::Error::new(cpal::ErrorKind::PermissionDenied)
        )));
        assert!(!retryable_device_error(&anyhow::anyhow!("Disk full")));
        assert_eq!(retry_delay(1), Duration::from_secs(1));
        assert_eq!(retry_delay(30), Duration::from_secs(16));
    }
    #[test]
    fn failed_consumer_drains_and_joins_producer_without_hiding_root_error() -> Result<()> {
        use super::*;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let spool = crate::audio_queue::Spool::new(16);
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(1));
            }
            // The producer still has retained audio to deliver after the ASR fails.
            tx.send(DevicePacket::Samples(spool.push(vec![1, 2, 3, 4]).unwrap()))
                .unwrap();
        });
        let result = finish_capture_driver(
            Err(anyhow::anyhow!("Original ASR failure")),
            &stop,
            rx,
            worker,
        );
        assert_eq!(result.unwrap_err().to_string(), "Original ASR failure");
        Ok(())
    }
    #[test]
    fn live_device_requests_keep_sources_independent_and_latest_selection_wins() {
        let microphone = super::DeviceSelection::new("Built-in microphone".into());
        let output = super::DeviceSelection::new("Headphones".into());
        assert_eq!(microphone.set("USB microphone"), Some(1));
        assert_eq!(microphone.set("USB microphone"), None);
        assert_eq!(microphone.set("Built-in microphone"), Some(2));
        assert_eq!(microphone.current(), (2, "Built-in microphone".into()));
        assert_eq!(output.current(), (0, "Headphones".into()));
    }
    #[test]
    fn brief_hesitations_do_not_finalize_but_long_silence_and_long_passages_do() {
        assert!(!super::should_finalize(16_000 * 3, true, 12_000));
        assert!(!super::should_finalize(16_000 * 4, true, 16_000));
        assert!(super::should_finalize(16_000 * 4, true, 32_000));
        assert!(!super::should_finalize(16_000 * 20, true, 0));
        assert!(super::should_finalize(16_000 * 24, true, 0));
    }

    use super::*;
    #[test]
    fn device_boundary_flushes_old_audio_and_preserves_the_real_time_gap() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = thread::spawn(move || -> Result<()> {
            for text in ["Before device change.", "After device change."] {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut socket = tungstenite::accept(stream)?;
                let update: Value = serde_json::from_str(socket.read()?.into_text()?.as_str())?;
                assert_eq!(update["session"]["endpointing_ms"], 1500);
                socket.send(Message::Text(
                    json!({"type":"session.updated"}).to_string().into(),
                ))?;
                loop {
                    if let Message::Text(message) = socket.read()? {
                        if serde_json::from_str::<Value>(&message)?["type"]
                            == "input_audio_buffer.commit"
                        {
                            socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":text,"words":[{"start":0.,"end":0.1}]}).to_string().into()))?;
                            socket.send(Message::Text(
                                json!({"type":"input_audio_buffer.committed"})
                                    .to_string()
                                    .into(),
                            ))?;
                            break;
                        }
                    }
                }
            }
            Ok(())
        });
        let (tx, rx) = mpsc::channel();
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        let first_time = Utc::now();
        let next_time = first_time + ChronoDuration::seconds(5);
        let mut started = first_time;
        let mut last = 0.;
        let mut first = true;
        let spool = crate::audio_queue::Spool::new(64_000);
        for packet in [
            DevicePacket::Boundary(first_time),
            DevicePacket::Samples(spool.push(vec![0; 3200])?),
            DevicePacket::Boundary(next_time),
            DevicePacket::Samples(spool.push(vec![0; 3200])?),
        ] {
            apply_device_packet(
                packet,
                &mut recognizer,
                &mut started,
                &mut last,
                &mut first,
                port,
                ModelChoice::Nemotron,
                &tx,
                "microphone",
            )?;
        }
        recognizer.finish(&tx, "microphone", started, &mut last)?;
        let segments: Vec<_> = rx
            .try_iter()
            .filter_map(|event| {
                if let AudioEvent::Transcript(segment) = event {
                    Some(segment)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].start, first_time);
        assert_eq!(segments[1].start, next_time);
        assert!(segments[0].end < segments[1].start);
        server
            .join()
            .map_err(|_| anyhow::anyhow!("Mock ASR server panicked"))??;
        Ok(())
    }
    #[test]
    fn transcription_connect_waits_for_session_confirmation() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (seen_tx, seen_rx) = mpsc::channel();
        let (allow_tx, allow_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let server = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            let mut socket = tungstenite::accept(stream)?;
            let _ = socket.read()?;
            socket.send(Message::Text(
                json!({"type":"session.created"}).to_string().into(),
            ))?;
            seen_tx.send(())?;
            allow_rx.recv()?;
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            Ok(())
        });
        let client = thread::spawn(move || {
            let _ = ready_tx.send(connect(port).map(|_| ()));
        });
        seen_rx.recv_timeout(Duration::from_secs(2))?;
        assert!(matches!(
            ready_rx.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        allow_tx.send(())?;
        ready_rx.recv_timeout(Duration::from_secs(2))??;
        server
            .join()
            .map_err(|_| anyhow::anyhow!("Server panicked"))??;
        client
            .join()
            .map_err(|_| anyhow::anyhow!("Client panicked"))?;
        Ok(())
    }

    #[test]
    fn realtime_partials_are_forwarded_before_the_authoritative_final() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            let mut socket = tungstenite::accept(stream)?;
            let _ = socket.read()?;
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            for value in [
                json!({"type":"conversation.item.input_audio_transcription.delta","delta":"hello"}),
                json!({"type":"conversation.item.input_audio_transcription.delta","delta":" world"}),
                json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Hello, world.","words":[{"start":0.,"end":1.2}]}),
                json!({"type":"input_audio_buffer.committed"}),
            ] {
                socket.send(Message::Text(value.to_string().into()))?;
            }
            Ok(())
        });
        let mut socket = connect(port)?;
        let (tx, rx) = mpsc::channel();
        let mut end = 0.;
        while !drain(&mut socket, &tx, "microphone", Utc::now(), &mut end)? {}
        let events: Vec<_> = rx.try_iter().collect();
        assert!(matches!(&events[0],AudioEvent::Partial {delta,..} if delta=="hello"));
        assert!(matches!(&events[1],AudioEvent::Partial {delta,..} if delta==" world"));
        assert!(
            matches!(&events[2],AudioEvent::Transcript(segment) if segment.text=="Hello, world.")
        );
        assert_eq!(end, 1.2);
        server
            .join()
            .map_err(|_| anyhow::anyhow!("WebSocket server panicked"))??;
        Ok(())
    }

    #[test]
    fn levels_are_live_even_while_inference_is_busy_and_expire_on_disconnect() {
        let levels = Levels::default();
        levels.update(false, &[0.1; 32]);
        levels.update(true, &[0.2; 32]);
        let (mic, system) = levels.values();
        assert!((mic - 0.1).abs() < 0.001 && (system - 0.2).abs() < 0.001);
        levels.update(false, &[0.; 32]);
        assert_eq!(levels.values().0, 0.);
        levels.output_updated.store(0, Ordering::Release);
        assert_eq!(levels.values().1, 0.);
    }
    #[test]
    fn capture_buffers_a_full_finalization_delay_for_different_device_buffers() {
        for callback_samples in [128, 512, 2048] {
            let (tx, rx) = mpsc::channel();
            let queued = AtomicUsize::new(0);
            let overflow = AtomicBool::new(false);
            let budget = 48_000 * 35;
            for _ in 0..(48_000 * 30 / callback_samples) {
                enqueue_audio(
                    &tx,
                    vec![0.0; callback_samples],
                    Instant::now(),
                    &queued,
                    budget,
                    &overflow,
                );
            }
            assert!(!overflow.load(Ordering::Relaxed));
            let buffered = queued.load(Ordering::Relaxed);
            let received: usize = rx
                .try_iter()
                .filter_map(Result::ok)
                .map(|data| data.samples.len())
                .sum();
            assert_eq!(received, buffered);
            // A stalled recognizer still cannot consume unbounded memory.
            enqueue_audio(
                &tx,
                vec![0.0; budget],
                Instant::now(),
                &queued,
                budget,
                &overflow,
            );
            assert!(overflow.load(Ordering::Relaxed));
            assert!(rx.try_recv().is_err());
            assert_eq!(queued.load(Ordering::Relaxed), buffered);
        }
    }
}

#[cfg(test)]
mod preprocessing_tests {
    use super::*;
    #[test]
    fn raw_audio_is_retained_while_clean_audio_and_levels_feed_the_asr_queue() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let reference = Arc::new(echo::Reference::default());
        let input: Vec<f32> = (0..3217)
            .map(|i| {
                if i == 3100 {
                    0.7
                } else {
                    0.1 * (i as f32 / 11.).sin()
                }
            })
            .collect();
        let (raw_tx, raw_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        raw_tx.send(Ok(CapturedAudio {
            samples: input.clone(),
            captured: Instant::now(),
        }))?;
        drop(raw_tx);
        let queued = AtomicUsize::new(input.len());
        let processed = AtomicUsize::new(0);
        let overflow = AtomicBool::new(false);
        let levels = Levels::default();
        preprocess_audio(
            raw_rx,
            &tx,
            &queued,
            &processed,
            &overflow,
            16_000,
            1,
            false,
            &AtomicBool::new(false),
            &AtomicBool::new(true),
            &levels,
            Some(reference),
            Some(dir.path().to_owned()),
            "microphone",
        )?;
        drop(tx);
        let clean = rx
            .into_iter()
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(anyhow::Error::msg)?
            .concat();
        assert!(!overflow.load(Ordering::Relaxed));
        assert_eq!(queued.load(Ordering::Relaxed), 0);
        assert_eq!(clean.len() / 2, input.len() + 128);
        let files = std::fs::read_dir(dir.path())?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let prepared = crate::audio_archive::prepare_wav(&files[0].path())?;
        let retained = hound::WavReader::open(prepared.path())?
            .samples::<i16>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(retained.len(), input.len());
        assert!(retained.iter().any(|sample| sample.unsigned_abs() > 1000));
        assert!(
            levels.values().0 > 0.,
            "Meter did not receive cleaned microphone audio"
        );
        Ok(())
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::*;
    #[test]
    fn all_three_engines_have_distinct_models_and_persisted_names() {
        assert_eq!(ModelChoice::default(), ModelChoice::Parakeet);
        assert_eq!(
            ModelChoice::ALL.map(|model| model.short_name()),
            ["Parakeet", "Nemotron", "Whisper"]
        );
        for model in ModelChoice::ALL {
            assert_eq!(
                serde_json::from_str::<ModelChoice>(&serde_json::to_string(&model).unwrap())
                    .unwrap(),
                model
            );
        }
        assert!(ModelChoice::Parakeet.model_file().contains("parakeet-tdt"));
        assert_ne!(
            ModelChoice::Parakeet.model_file(),
            ModelChoice::Nemotron.model_file()
        );
    }
    #[test]
    fn silent_output_is_ready_but_missing_microphone_samples_time_out() {
        let now = Instant::now();
        let output = DeviceReadiness::new(true, now);
        assert!(output.ready);
        assert!(!output.timed_out(now + Duration::from_secs(3600)));
        let mut mic = DeviceReadiness::new(false, now);
        assert!(!mic.timed_out(now + Duration::from_secs(9)));
        assert!(mic.timed_out(now + Duration::from_secs(10)));
        mic.ready = true;
        assert!(!mic.timed_out(now + Duration::from_secs(3600)));
    }
}

#[cfg(test)]
mod live_poll_latency_tests {
    use super::*;
    #[test]
    fn small_device_packets_are_not_throttled_waiting_for_tokens() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (release, wait) = mpsc::channel();
        let server = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(stream)?;
            let _ = socket.read()?;
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            let mut count = 0;
            while count < 100 * 128 * 2 {
                if let Message::Binary(bytes) = socket.read()? {
                    count += bytes.len();
                }
            }
            let _ = wait.recv_timeout(Duration::from_secs(5));
            Ok(())
        });
        let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
        let (tx, _rx) = mpsc::channel();
        let started = Utc::now();
        let clock = Instant::now();
        for _ in 0..100 {
            recognizer.push(vec![0; 128 * 2], &tx, "microphone", started)?;
            recognizer.poll(&tx, "microphone", started, &mut 0.)?;
        }
        if let Recognizer::Nemotron(live) = &mut recognizer {
            live.flush_pending(&tx, "microphone")?;
        }
        let elapsed = clock.elapsed();
        let _ = release.send(());
        drop(recognizer);
        server
            .join()
            .map_err(|_| anyhow::anyhow!("ASR test server panicked"))??;
        eprintln!("100 device packets (800ms audio), polling elapsed: {elapsed:?}");
        assert!(
            elapsed < Duration::from_millis(800),
            "Polling alone fell behind live audio: {elapsed:?}"
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/audio_runtime_launch.rs"]
mod runtime_launch_contracts;

#[cfg(test)]
#[path = "../tests/unit/preprocessing_edges.rs"]
mod preprocessing_edge_contracts;

#[cfg(test)]
#[path = "../tests/unit/buffered_transcription.rs"]
mod buffered_transcription_contracts;

#[cfg(test)]
mod live_packet_model_test {
    use super::*;
    #[test]
    #[ignore = "requires installed Nemotron; replays a WAV without audio devices or database writes"]
    fn small_callbacks_do_not_accumulate_real_engine_backlog() -> Result<()> {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let local = manifest.join("fixtures/asr/spoken.wav");
        let default = if local.is_file() {
            local
        } else {
            manifest.join("../../fixtures/asr/spoken.wav")
        };
        let fixture = std::env::var_os("WORKLOG_LATENCY_WAV")
            .map(PathBuf::from)
            .unwrap_or(default);
        let external_port = std::env::var("WORKLOG_LATENCY_PORT")
            .ok()
            .map(|p| p.parse::<u16>())
            .transpose()?;
        let runtime = if external_port.is_none() {
            Some(Runtime::start_with_model(ModelChoice::Nemotron)?)
        } else {
            None
        };
        let port = external_port
            .or_else(|| runtime.as_ref().map(|r| r.port))
            .ok_or_else(|| anyhow::anyhow!("No runtime port"))?;
        let wav = hound::WavReader::open(&fixture)?;
        let duration = f64::from(wav.duration()) / f64::from(wav.spec().sample_rate);
        let (events, received) = mpsc::channel();
        let clock = Instant::now();
        stream_wav_in_chunks(port, &fixture, ModelChoice::Nemotron, events, None, 10)?;
        let elapsed = clock.elapsed().as_secs_f64();
        let all: Vec<_> = received.try_iter().collect();
        assert!(
            all.iter()
                .any(|e| matches!(e, AudioEvent::Partial { delta, .. } if !delta.is_empty())),
            "No live words"
        );
        assert!(
            all.iter()
                .any(|e| matches!(e, AudioEvent::Transcript(segment) if !segment.text.is_empty())),
            "No final transcript"
        );
        eprintln!(
            "10 ms callbacks, {:.3}s audio, {:.3}s elapsed, {:.3}s tail backlog",
            duration,
            elapsed,
            elapsed - duration
        );
        assert!(
            elapsed - duration < 1.5,
            "Realtime inference accumulated {:.3}s backlog",
            elapsed - duration
        );
        Ok(())
    }
}

#[cfg(test)]
mod output_filter_tests {
    use super::*;
    #[test]
    fn exclusion_failures_block_output_without_blocking_the_microphone() {
        fn denied() -> Result<()> {
            bail!("OS rejected the exclusion")
        }
        assert!(filter_output_with(false, Some(denied)).is_ok());
        let error = filter_output_with(true, Some(denied)).unwrap_err();
        assert!(format!("{error:#}").contains("Could not exclude Spotify"));
        assert!(format!("{error:#}").contains("OS rejected"));
        assert!(filter_output_with(true, None).is_ok());
    }
}
