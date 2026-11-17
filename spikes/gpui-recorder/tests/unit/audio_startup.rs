use super::*;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
struct Canned {
    server: local_audio::canned_speech::Server,
    selections: Mutex<Vec<(String, bool, String)>>,
    runtime_error: bool,
    stream_error: bool,
}
impl Canned {
    fn new() -> Result<Self> {
        Ok(Self {
            server: local_audio::canned_speech::Server::start()?,
            selections: Mutex::default(),
            runtime_error: false,
            stream_error: false,
        })
    }
}
impl StartupBackend for Canned {
    fn runtime(&self, _: ModelChoice, _: &Path) -> Result<(Option<Runtime>, u16)> {
        if self.runtime_error {
            bail!("Canned runtime startup failure");
        }
        Ok((None, self.server.port))
    }
    fn capture(
        &self,
        port: u16,
        selections: Vec<(String, bool, String)>,
        options: CaptureOptions,
        events: mpsc::Sender<AudioEvent>,
    ) -> Capture {
        assert_eq!(
            port,
            if options.transcribe {
                self.server.port
            } else {
                0
            }
        );
        assert!(options.audio_directory.is_some());
        assert!(!options.microphone_muted);
        *self.selections.lock().unwrap() = selections.clone();
        Capture::start_with_host(port, selections, options, events, || {
            let mut host = local_audio::canned::Host::new(
                cpal::SampleFormat::F32,
                local_audio::canned::Fault::None,
            );
            host.device.sample_count = 9600;
            host
        })
    }
    fn stream(
        &self,
        port: u16,
        path: &Path,
        _: ModelChoice,
        events: mpsc::Sender<AudioEvent>,
        levels: Arc<local_audio::Levels>,
    ) -> Result<()> {
        assert_eq!(port, self.server.port);
        assert_eq!(
            path.file_name().and_then(|p| p.to_str()),
            Some("fixture.wav")
        );
        if self.stream_error {
            bail!("Canned fixture failure");
        }
        levels.update(false, &[0.2; 64]);
        events.send(AudioEvent::Ready)?;
        Ok(())
    }
}
fn models() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("models"))?;
    std::fs::write(
        dir.path()
            .join("models")
            .join(ModelChoice::Nemotron.model_file()),
        [],
    )?;
    Ok(dir)
}

#[test]
fn startup_validates_models_runtime_and_audio_directory_before_capture() -> Result<()> {
    let dir = models()?;
    let backend = Arc::new(Canned::new()?);
    let base = dir.path();
    let missing = Session::start_with(
        &AudioSettings::default(),
        ModelChoice::Whisper,
        &base.join("audio"),
        base,
        None,
        backend.clone(),
    );
    assert!(
        missing
            .err()
            .is_some_and(|e| e.to_string().contains("not installed"))
    );
    assert!(backend.selections.lock().unwrap().is_empty());
    let mut failing = Canned::new()?;
    failing.runtime_error = true;
    let result = Session::start_with(
        &AudioSettings::default(),
        ModelChoice::Nemotron,
        &base.join("audio"),
        base,
        None,
        Arc::new(failing),
    );
    assert!(
        result
            .err()
            .is_some_and(|e| e.to_string() == "Canned runtime startup failure")
    );
    let blocked = base.join("blocked");
    std::fs::write(&blocked, "file")?;
    let result = Session::start_with(
        &AudioSettings::default(),
        ModelChoice::Nemotron,
        &blocked,
        base,
        None,
        backend.clone(),
    );
    assert!(
        result
            .err()
            .is_some_and(|e| e.to_string().contains("Cannot create"))
    );
    assert!(backend.selections.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn normal_startup_arms_both_sources_and_normalizes_default_device_names() -> Result<()> {
    for (input, output, expected_input, expected_output) in [
        (SYSTEM_DEFAULT, "Canned device", "", "Canned device"),
        ("Canned device", SYSTEM_DEFAULT, "Canned device", ""),
    ] {
        let dir = models()?;
        let backend = Arc::new(Canned::new()?);
        let devices = AudioSettings {
            retain_audio: true,
            transcribe: true,
            input: input.into(),
            output: output.into(),
            ..Default::default()
        };
        let session = Session::start_with(
            &devices,
            ModelChoice::Nemotron,
            &dir.path().join("audio"),
            dir.path(),
            None,
            backend.clone(),
        )?;
        assert!(matches!(session.source, Source::Live(_)));
        assert_eq!(
            *backend.selections.lock().unwrap(),
            vec![
                ("microphone".into(), false, expected_input.into()),
                ("system audio".into(), true, expected_output.into())
            ]
        );
        let mut recording = Recording::Running(session);
        let until = Instant::now() + Duration::from_secs(3);
        while recording.is_starting() {
            recording.poll();
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(recording.button_state(), ButtonState::OnAir);
        recording.stop();
        let until = Instant::now() + Duration::from_secs(3);
        while recording.is_finishing() {
            recording.poll();
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(recording.button_state(), ButtonState::Idle);
    }
    Ok(())
}

#[test]
fn fixture_startup_delivers_ready_or_the_stream_error_and_finishes_its_worker() -> Result<()> {
    for fails in [false, true] {
        let dir = models()?;
        std::fs::write(dir.path().join("fixture.wav"), b"fixture")?;
        let mut backend = Canned::new()?;
        backend.stream_error = fails;
        let session = Session::start_with(
            &AudioSettings::default(),
            ModelChoice::Nemotron,
            &dir.path().join("audio"),
            dir.path(),
            Some(dir.path().join("fixture.wav")),
            Arc::new(backend),
        )?;
        assert!(matches!(session.source, Source::Fixture { .. }));
        assert!(session.readiness.pending.contains("fixture"));
        let event = session.events.recv_timeout(Duration::from_secs(2))?;
        if fails {
            assert!(matches!(event,AudioEvent::Error(e) if e.contains("Canned fixture failure")));
        } else {
            assert!(matches!(event, AudioEvent::Ready));
        }
        let until = Instant::now() + Duration::from_secs(2);
        while !session.source.finished() {
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        if let Source::Fixture { stop, .. } = &session.source {
            assert!(stop.load(Ordering::Relaxed));
        }
    }
    Ok(())
}

#[test]
fn native_whisper_startup_needs_no_server_and_native_stream_reports_a_bad_fixture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (runtime, port) = NativeStartup.runtime(ModelChoice::Whisper, dir.path())?;
    assert!(runtime.is_none());
    assert_eq!(port, 0);
    let (empty_tx, _) = mpsc::channel();
    let empty = NativeStartup.capture(
        0,
        vec![],
        CaptureOptions {
            transcribe: true,
            model: ModelChoice::Whisper,
            audio_directory: None,
            retain_audio: false,
            microphone_muted: false,
        },
        empty_tx,
    );
    assert!(empty.finished());
    let server = local_audio::canned_speech::Server::start()?;
    let (tx, _) = mpsc::channel();
    assert!(
        NativeStartup
            .stream(
                server.port,
                &dir.path().join("missing.wav"),
                ModelChoice::Nemotron,
                tx,
                Arc::default()
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn native_runtime_adapter_preserves_model_port_and_process_lifetime() -> Result<()> {
    const CHILD: &str = "WORKLOG_STARTUP_ADAPTER_CHILD";
    if std::env::var_os(CHILD).is_some() {
        use std::os::unix::fs::PermissionsExt;
        let home = PathBuf::from(std::env::var_os("HOME").context("Missing test home")?);
        let models = home.join("Library/Application Support/team-up/models");
        std::fs::create_dir_all(&models)?;
        let executable = home.join("canned-engine");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s' \"$$\" > \"$WORKLOG_STARTUP_PID\"\nexec /bin/cat >/dev/null\n",
        )?;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))?;
        for model in [ModelChoice::Nemotron, ModelChoice::Parakeet] {
            assert!(NativeStartup.runtime(model, &home.join("logs")).is_err());
            std::fs::write(models.join(model.model_file()), [])?;
            let (runtime, port) = NativeStartup.runtime(model, &home.join("logs"))?;
            let runtime = runtime.context("Native adapter lost the runtime")?;
            assert_eq!(runtime.model, model);
            assert_eq!(runtime.port, port);
            assert!(port > 0);
            let pid_file = home.join("engine.pid");
            let until = Instant::now() + Duration::from_secs(15);
            let pid = loop {
                if let Ok(text) = std::fs::read_to_string(&pid_file) {
                    if let Ok(pid) = text.parse::<u32>() {
                        break pid;
                    }
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(1));
            };
            drop(runtime);
            assert!(
                !std::process::Command::new("/bin/kill")
                    .args(["-0", &pid.to_string()])
                    .stderr(std::process::Stdio::null())
                    .status()?
                    .success()
            );
            std::fs::remove_file(pid_file)?;
        }
        return Ok(());
    }
    let home = tempfile::tempdir()?;
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "slices::audio::sensor::startup_contracts::native_runtime_adapter_preserves_model_port_and_process_lifetime", "--nocapture"])
        .env(CHILD, "1").env("HOME", home.path())
        .env("WORKLOG_STARTUP_PID", home.path().join("engine.pid"))
        .env("WORKLOG_SPEECH_RUNTIME", home.path().join("canned-engine"))
        .output()?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn recording_count(directory: &Path) -> Result<usize> {
    if !directory.exists() {
        return Ok(0);
    }
    Ok(std::fs::read_dir(directory)?
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "opus"))
        .count())
}
fn stop_session(mut recording: Recording) -> Result<Vec<AudioEvent>> {
    recording.stop();
    let mut events = vec![];
    let until = Instant::now() + Duration::from_secs(5);
    while recording.is_running() || recording.is_finishing() {
        events.extend(recording.poll());
        anyhow::ensure!(Instant::now() < until, "Sensor did not drain");
        thread::sleep(Duration::from_millis(2));
    }
    Ok(events)
}
#[test]
fn audio_only_needs_no_model_or_transcription_runtime_and_saves_opus() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut backend = Canned::new()?;
    backend.runtime_error = true; // Any ASR startup would fail this test.
    let backend = Arc::new(backend);
    let directory = dir.path().join("audio");
    let devices = AudioSettings {
        transcribe: false,
        ..Default::default()
    };
    let mut session = Session::start_with(
        &devices,
        ModelChoice::Nemotron,
        &directory,
        dir.path(),
        None,
        backend.clone(),
    )?;
    session.events.recv_timeout(Duration::from_secs(2))?;
    let _ = &mut session;
    stop_session(Recording::Running(session))?;
    assert_eq!(backend.server.bytes.load(Ordering::Relaxed), 0);
    assert_eq!(recording_count(&directory)?, 2);
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if !path.extension().is_some_and(|ext| ext == "opus") {
            continue;
        }
        let prepared = crate::audio_archive::prepare_wav(&path)?;
        let wav = hound::WavReader::open(prepared.path())?;
        assert!(wav.duration() > 0);
    }
    Ok(())
}
#[test]
fn transcript_only_transcribes_without_saving_audio() -> Result<()> {
    let dir = models()?;
    let backend = Arc::new(Canned::new()?);
    let directory = dir.path().join("audio");
    let devices = AudioSettings {
        retain_audio: false,
        ..Default::default()
    };
    let session = Session::start_with(
        &devices,
        ModelChoice::Nemotron,
        &directory,
        dir.path(),
        None,
        backend.clone(),
    )?;
    session.events.recv_timeout(Duration::from_secs(2))?;
    thread::sleep(Duration::from_millis(30));
    let events = stop_session(Recording::Running(session))?;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AudioEvent::Transcript(_)))
    );
    assert!(backend.server.bytes.load(Ordering::Relaxed) > 0);
    assert_eq!(recording_count(&directory)?, 0);
    Ok(())
}
#[test]
fn changing_audio_and_transcript_modes_keeps_the_same_capture_alive() -> Result<()> {
    let dir = models()?;
    let backend = Arc::new(Canned::new()?);
    let devices = AudioSettings::default();
    let session = Session::start_with(
        &devices,
        ModelChoice::Nemotron,
        &dir.path().join("audio"),
        dir.path(),
        None,
        backend.clone(),
    )?;
    session.events.recv_timeout(Duration::from_secs(2))?;
    let mut recording = Recording::Running(session);
    let until = Instant::now() + Duration::from_secs(3);
    while backend.server.bytes.load(Ordering::Relaxed) == 0 {
        recording.poll();
        anyhow::ensure!(
            Instant::now() < until,
            "Fixture audio did not reach transcription"
        );
        thread::sleep(Duration::from_millis(2));
    }
    let mut settings = devices;
    settings.retain_audio = false;
    assert!(recording.set_devices(&settings));
    settings.transcribe = false;
    assert!(recording.set_devices(&settings));
    let until = Instant::now() + Duration::from_secs(3);
    let mut finalized = false;
    while !finalized {
        finalized |= recording
            .poll()
            .iter()
            .any(|event| matches!(event, AudioEvent::Transcript(_)));
        anyhow::ensure!(
            Instant::now() < until,
            "Disabling transcription did not finalize speech"
        );
        thread::sleep(Duration::from_millis(2));
    }
    let Recording::Running(session) = &recording else {
        panic!("Capture stopped with transcription");
    };
    let Source::Live(capture) = &session.source else {
        panic!("Missing native capture");
    };
    assert!(!capture.finished());
    assert!(!capture.retaining.load(Ordering::Relaxed));
    assert_eq!(
        capture.set_device(false, ""),
        None,
        "Audio device was reopened"
    );
    settings.retain_audio = true;
    assert!(recording.set_devices(&settings));
    stop_session(recording)?;
    Ok(())
}
#[test]
fn missing_model_on_later_transcript_start_does_not_stop_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let backend = Arc::new(Canned::new()?);
    let mut devices = AudioSettings {
        transcribe: false,
        ..Default::default()
    };
    let session = Session::start_with(
        &devices,
        ModelChoice::Nemotron,
        &dir.path().join("audio"),
        dir.path(),
        None,
        backend,
    )?;
    session.events.recv_timeout(Duration::from_secs(2))?;
    let mut recording = Recording::Running(session);
    devices.transcribe = true;
    assert!(recording.set_devices(&devices));
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if recording
            .poll()
            .iter()
            .any(|event| matches!(event, AudioEvent::TranscriptionUnavailable(_)))
        {
            break;
        }
        anyhow::ensure!(Instant::now() < until, "Missing model was not reported");
        thread::sleep(Duration::from_millis(2));
    }
    assert!(recording.is_running());
    assert_eq!(
        recording.transcript_phase(),
        crate::host::protocol::Phase::Failed
    );
    stop_session(recording)?;
    Ok(())
}

#[test]
fn enabling_transcription_later_loads_asynchronously_without_reopening_devices() -> Result<()> {
    let dir = models()?;
    let backend = Arc::new(Canned::new()?);
    let mut settings = AudioSettings {
        transcribe: false,
        ..Default::default()
    };
    let session = Session::start_with(
        &settings,
        ModelChoice::Nemotron,
        &dir.path().join("audio"),
        dir.path(),
        None,
        backend.clone(),
    )?;
    session.events.recv_timeout(Duration::from_secs(2))?;
    let mut recording = Recording::Running(session);
    settings.transcribe = true;
    assert!(recording.set_devices(&settings));
    let until = Instant::now() + Duration::from_secs(3);
    while recording.transcript_phase() != crate::host::protocol::Phase::Running {
        recording.poll();
        anyhow::ensure!(Instant::now() < until, "Transcription did not load");
        thread::sleep(Duration::from_millis(2));
    }
    let Recording::Running(session) = &recording else {
        panic!("Audio capture restarted")
    };
    assert_eq!(
        session.transcription.as_ref().and_then(|t| t.port),
        Some(backend.server.port)
    );
    let Source::Live(capture) = &session.source else {
        panic!("No live capture")
    };
    assert!(capture.retaining.load(Ordering::Relaxed));
    assert!(!capture.finished());
    assert_eq!(capture.set_device(false, ""), None);
    stop_session(recording)?;
    Ok(())
}

#[test]
fn stopping_waits_for_pending_model_startup_before_releasing_the_sensor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let backend = Arc::new(Canned::new()?);
    let (mut session, _events, _levels) = super::lifecycle_contracts::session();
    let (tx, rx) = mpsc::channel();
    session.transcription = Some(Transcription {
        desired: true,
        port: None,
        pending: Some(rx),
        error: None,
        backend: backend.clone(),
        model: ModelChoice::Nemotron,
        directory: dir.path().into(),
        base: dir.path().into(),
    });
    let mut recording = Recording::Running(session);
    recording.stop();
    for _ in 0..20 {
        recording.poll();
        thread::sleep(Duration::from_millis(1));
    }
    assert!(
        recording.is_finishing(),
        "Pending model worker was abandoned"
    );
    tx.send(Ok((None, backend.server.port)))?;
    stop_session(recording)?;
    Ok(())
}
