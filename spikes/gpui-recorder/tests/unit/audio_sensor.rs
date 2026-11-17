use super::*;
use std::time::{Duration, Instant};

pub(crate) fn session() -> (Session, mpsc::Sender<AudioEvent>, Arc<local_audio::Levels>) {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let worker = thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(1));
        }
    });
    let levels = Arc::new(local_audio::Levels::default());
    let (tx, events) = mpsc::channel();
    (
        Session {
            source: Source::Fixture {
                worker,
                stop,
                levels: levels.clone(),
            },
            events,
            _runtime: None,
            transcription: None,
            readiness: Readiness::new(&["microphone", "system audio"]),
            failed_input: false,
            failed_output: false,
            pending_devices: BTreeMap::new(),
            recovering_transcription: BTreeSet::new(),
        },
        tx,
        levels,
    )
}

fn drain(recording: &mut Recording) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while recording.is_finishing() && Instant::now() < deadline {
        recording.poll();
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(recording.button_state(), ButtonState::Idle);
}

#[test]
fn live_capture_wrapper_tracks_devices_levels_and_shutdown_with_canned_hardware() -> Result<()> {
    use local_audio::{
        canned::{Fault, Host},
        canned_speech::Server,
    };
    let server = Server::start()?;
    let (tx, events) = mpsc::channel();
    let capture = Capture::start_with_host(
        server.port,
        vec![
            ("microphone".into(), false, String::new()),
            ("system audio".into(), true, String::new()),
        ],
        CaptureOptions {
            transcribe: true,
            model: ModelChoice::Nemotron,
            audio_directory: None,
            retain_audio: false,
            microphone_muted: false,
        },
        tx,
        || {
            let mut host = Host::new(cpal::SampleFormat::F32, Fault::None);
            host.device.sample_count = 4800;
            host
        },
    );
    let levels = capture.levels.clone();
    let mut recording = Recording::Running(Session {
        source: Source::Live(capture),
        events,
        _runtime: None,
        transcription: None,
        readiness: Readiness::new(&["microphone", "system audio"]),
        failed_input: false,
        failed_output: false,
        pending_devices: BTreeMap::new(),
        recovering_transcription: BTreeSet::new(),
    });
    let until = Instant::now() + Duration::from_secs(3);
    while recording.is_starting() {
        recording.poll();
        assert!(
            Instant::now() < until,
            "Canned capture did not become ready"
        );
        thread::sleep(Duration::from_millis(1));
    }
    levels.update(false, &[0.15; 64]);
    levels.update(true, &[0.2; 64]);
    assert!(recording.audio_active());
    assert!(recording.input_level() > 0.);
    assert!(recording.levels().iter().any(|level| *level > 0.));
    let devices = AudioSettings {
        retain_audio: true,
        transcribe: true,
        input: "Canned device".into(),
        output: "Canned device".into(),
        ..Default::default()
    };
    assert!(recording.set_devices(&devices));
    assert!(recording.switching_source(false));
    assert!(recording.switching_source(true));
    assert_eq!(recording.button_state(), ButtonState::Switching);
    let until = Instant::now() + Duration::from_secs(3);
    while recording.switching_source(false) || recording.switching_source(true) {
        recording.poll();
        assert!(
            Instant::now() < until,
            "Canned device changes were not acknowledged"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!recording.set_devices(&devices));
    assert_eq!(recording.button_state(), ButtonState::OnAir);
    // Changing to the OS default must normalize the display label to an empty selection.
    assert!(recording.set_devices(&AudioSettings {
        retain_audio: true,
        transcribe: true,
        input: SYSTEM_DEFAULT.into(),
        output: SYSTEM_DEFAULT.into(),
        ..Default::default()
    }));
    recording.stop();
    assert!(recording.is_finishing());
    drain(&mut recording);
    Ok(())
}

#[test]
fn losing_one_ready_source_keeps_the_other_recording_and_its_meter_visible() -> Result<()> {
    for failed in ["microphone", "system audio"] {
        let (s, tx, levels) = session();
        let mut recording = Recording::Running(s);
        levels.update(false, &[0.15; 64]);
        levels.update(true, &[0.25; 64]);
        assert!(recording.audio_active());
        assert!(recording.input_level() > 0.1);
        assert_eq!(recording.source_levels(), (0., 0.));
        assert_eq!(recording.levels(), [0.; 5]);
        assert!(!recording.take_on_air_cue());
        tx.send(AudioEvent::SourceReady {
            source: "microphone".into(),
        })?;
        recording.poll();
        assert!(recording.is_starting());
        tx.send(AudioEvent::SourceReady {
            source: "system audio".into(),
        })?;
        recording.poll();
        assert!(!recording.is_starting());
        assert!(recording.take_on_air_cue());
        assert!(!recording.take_on_air_cue());
        assert!(recording.source_levels().1 > 0.2);
        tx.send(AudioEvent::Error(format!("{failed}: Device disconnected")))?;
        assert_eq!(recording.poll().len(), 1);
        assert!(recording.is_running());
        assert!(recording.levels().iter().any(|v| *v > 0.));
        let other = if failed == "microphone" {
            "system audio"
        } else {
            "microphone"
        };
        tx.send(AudioEvent::Error(format!("{other}: Device disconnected")))?;
        recording.poll();
        assert!(!recording.is_running());
        assert_eq!(recording.source_levels(), (0., 0.));
        assert_eq!(recording.input_level(), 0.);
        assert!(!recording.audio_active());
        drain(&mut recording);
    }
    Ok(())
}

#[test]
fn recovery_ignores_stale_device_replies_and_keeps_transcription_status_separate() -> Result<()> {
    let (mut s, tx, _) = session();
    s.readiness.pending.clear();
    s.readiness.announced = true;
    let mut recording = Recording::Running(s);
    assert!(!recording.switching_source(false));
    for (source, output) in [("microphone", false), ("system audio", true)] {
        for generation in [3, 2] {
            tx.send(AudioEvent::Recovering {
                source: source.into(),
                generation,
                message: "Retrying".into(),
            })?;
            recording.poll();
        }
        assert!(recording.switching_source(output));
        tx.send(AudioEvent::SourceReady {
            source: source.into(),
        })?;
        tx.send(AudioEvent::DeviceReady {
            source: source.into(),
            generation: 2,
        })?;
        recording.poll();
        assert_eq!(recording.button_state(), ButtonState::Switching);
        tx.send(AudioEvent::TranscriptionConnection {
            source: source.into(),
            recovering: true,
        })?;
        recording.poll();
        assert_eq!(recording.button_state(), ButtonState::Reconnecting);
        tx.send(AudioEvent::DeviceReady {
            source: source.into(),
            generation: 3,
        })?;
        tx.send(AudioEvent::TranscriptionConnection {
            source: source.into(),
            recovering: false,
        })?;
        recording.poll();
        assert_eq!(recording.button_state(), ButtonState::OnAir);
        assert!(!recording.switching_source(output));
    }
    assert!(!recording.set_devices(&AudioSettings::default()));
    recording.stop();
    assert!(
        recording
            .toggle(
                &AudioSettings::default(),
                ModelChoice::Nemotron,
                Path::new(".")
            )
            .is_err()
    );
    recording.stop();
    drain(&mut recording);
    Ok(())
}

#[test]
fn startup_channel_loss_and_cancelled_startup_have_explicit_terminal_states() -> Result<()> {
    let (tx, result) = mpsc::channel();
    let mut recording = Recording::Preparing(Preparation {
        result,
        cancelled: false,
        devices: AudioSettings::default(),
    });
    let devices = AudioSettings {
        retain_audio: true,
        transcribe: true,
        input: "Selected microphone".into(),
        ..Default::default()
    };
    assert!(recording.set_devices(&devices));
    let Recording::Preparing(p) = &recording else {
        panic!("Preparation lost")
    };
    assert_eq!(p.devices.input, devices.input);
    drop(tx);
    assert!(
        matches!(recording.poll().as_slice(), [AudioEvent::Error(e)] if e.contains("worker stopped"))
    );
    assert!(!recording.set_devices(&devices));
    recording.stop();
    assert_eq!(recording.button_state(), ButtonState::Idle);

    let (tx, result) = mpsc::channel();
    recording = Recording::Preparing(Preparation {
        result,
        cancelled: false,
        devices,
    });
    recording.toggle(
        &AudioSettings::default(),
        ModelChoice::Nemotron,
        Path::new("."),
    )?;
    assert!(!recording.is_starting());
    assert!(recording.is_finishing());
    tx.send(Err(anyhow::anyhow!("Cancelled startup")))
        .map_err(|_| anyhow::anyhow!("startup receiver closed"))?;
    assert!(recording.poll().is_empty());
    assert_eq!(recording.button_state(), ButtonState::Idle);
    Ok(())
}

#[test]
fn prepared_sessions_activate_and_unattributed_errors_stop_capture() -> Result<()> {
    let (s, events, _) = session();
    let (tx, result) = mpsc::channel();
    let mut recording = Recording::Preparing(Preparation {
        result,
        cancelled: false,
        devices: AudioSettings::default(),
    });
    tx.send(Ok(s))
        .map_err(|_| anyhow::anyhow!("startup receiver closed"))?;
    recording.poll();
    assert!(recording.is_running());
    assert_eq!(recording.button_state(), ButtonState::Starting);
    events.send(AudioEvent::Error("Transcription worker disappeared".into()))?;
    assert_eq!(recording.poll().len(), 1);
    assert!(!recording.is_running());
    drain(&mut recording);
    Ok(())
}

#[test]
fn on_air_player_receives_a_private_wav_and_muting_or_errors_never_play_audio() -> Result<()> {
    use std::{os::unix::fs::PermissionsExt, process::Command};
    let directory = tempfile::tempdir()?;
    let player = directory.path().join("canned-player");
    std::fs::write(&player, b"#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$WORKLOG_CUE_ARGUMENTS\"\n/bin/cp \"$3\" \"$WORKLOG_CUE_WAVE\"\n")?;
    std::fs::set_permissions(&player, std::fs::Permissions::from_mode(0o700))?;
    let args = directory.path().join("arguments");
    let wave = directory.path().join("copied.wav");
    let command = || {
        let mut command = Command::new(&player);
        command
            .env("WORKLOG_CUE_ARGUMENTS", &args)
            .env("WORKLOG_CUE_WAVE", &wave);
        command
    };
    assert!(play_on_air_with(true, command()).is_none());
    assert!(!args.exists());
    play_on_air_with(false, command())
        .context("Missing playback worker")?
        .join()
        .map_err(|_| anyhow::anyhow!("Playback worker panicked"))??;
    let arguments = std::fs::read_to_string(&args)?;
    let arguments = arguments.lines().collect::<Vec<_>>();
    assert_eq!(&arguments[..2], ["-v", "0.35"]);
    assert_eq!(arguments.len(), 3);
    assert!(arguments[2].ends_with(".wav"));
    assert!(
        !Path::new(arguments[2]).exists(),
        "Temporary cue survived playback"
    );
    assert_eq!(std::fs::read(wave)?, on_air_wave());
    let error = play_on_air_with(false, Command::new(directory.path().join("missing-player")))
        .context("Missing failure worker")?
        .join()
        .map_err(|_| anyhow::anyhow!("Playback worker panicked"))?
        .unwrap_err();
    assert!(error.downcast_ref::<std::io::Error>().is_some());
    Ok(())
}

#[test]
fn native_on_air_entry_obeys_both_mute_flags_without_changing_the_parent_environment() -> Result<()>
{
    const CASE: &str = "WORKLOG_CUE_MUTE_CASE";
    if let Ok(case) = std::env::var(CASE) {
        assert!(
            std::env::var_os(if case == "fixture" {
                "WORKLOG_AUDIO_FIXTURE"
            } else {
                "WORKLOG_MUTE_CUES"
            })
            .is_some()
        );
        play_on_air();
        return Ok(());
    }
    let test = format!(
        "{}::native_on_air_entry_obeys_both_mute_flags_without_changing_the_parent_environment",
        module_path!()
            .split_once("::")
            .context("Missing test module")?
            .1
    );
    for case in ["fixture", "mute"] {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &test])
            .env(CASE, case)
            .env_remove("WORKLOG_AUDIO_FIXTURE")
            .env_remove("WORKLOG_MUTE_CUES")
            .env(
                if case == "fixture" {
                    "WORKLOG_AUDIO_FIXTURE"
                } else {
                    "WORKLOG_MUTE_CUES"
                },
                "1",
            );
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Muted cue case {case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn toggling_a_running_session_starts_draining_and_rejects_a_second_toggle() -> Result<()> {
    let (session, _, _) = session();
    let mut recording = Recording::Running(session);
    let options = AudioSettings::default();
    recording.toggle(&options, ModelChoice::Nemotron, Path::new("unused"))?;
    assert!(recording.is_finishing());
    assert_eq!(recording.button_state(), ButtonState::Finishing);
    assert_eq!(
        recording
            .toggle(&options, ModelChoice::Nemotron, Path::new("unused"))
            .unwrap_err()
            .to_string(),
        "Finishing the previous recording"
    );
    assert!(recording.is_finishing());
    drain(&mut recording);
    assert_eq!(ButtonState::Idle.label(), "Record");
    let generic = CaptureProblem::from_error("A local recording error");
    assert_eq!(generic.summary, "Recording could not start");
    assert_eq!(generic.details, "A local recording error");
    assert!(generic.help.contains("Settings"));
    Ok(())
}

#[test]
fn native_startup_errors_and_cancelled_startup_leave_a_reusable_idle_recorder() -> Result<()> {
    const CASE: &str = "WORKLOG_NATIVE_STARTUP_ERROR_CASE";
    if let Ok(case) = std::env::var(CASE) {
        let mut recording = Recording::default();
        let options = AudioSettings::default();
        recording.toggle(&options, ModelChoice::Nemotron, Path::new("unused"))?;
        assert_eq!(recording.button_state(), ButtonState::Starting);
        if case == "cancel" {
            recording.toggle(&options, ModelChoice::Nemotron, Path::new("unused"))?;
            assert!(recording.is_finishing());
        }
        let until = Instant::now() + Duration::from_secs(5);
        let mut errors = vec![];
        while recording.button_state() != ButtonState::Idle {
            errors.extend(recording.poll());
            anyhow::ensure!(Instant::now() < until, "Native startup did not resolve");
            thread::sleep(Duration::from_millis(1));
        }
        if case == "cancel" {
            assert!(errors.is_empty());
        } else {
            assert!(
                matches!(errors.as_slice(), [AudioEvent::Error(error)] if error.starts_with("Recording startup:"))
            );
            if case == "missing-model" {
                assert!(
                    matches!(&errors[0], AudioEvent::Error(error) if error.contains("model is not installed"))
                );
            }
        }
        assert!(!recording.is_running());
        assert!(!recording.take_on_air_cue());
        // A failed/cancelled preparation must not retain a worker or result
        // channel that prevents a fresh attempt.
        recording.toggle(&options, ModelChoice::Nemotron, Path::new("unused"))?;
        assert_eq!(recording.button_state(), ButtonState::Starting);
        recording.toggle(&options, ModelChoice::Nemotron, Path::new("unused"))?;
        let until = Instant::now() + Duration::from_secs(5);
        while recording.button_state() != ButtonState::Idle {
            assert!(
                recording.poll().is_empty(),
                "Cancelled retry exposed a stale failure"
            );
            anyhow::ensure!(Instant::now() < until, "Retry cancellation did not resolve");
            thread::sleep(Duration::from_millis(1));
        }
        return Ok(());
    }
    let test = format!(
        "{}::native_startup_errors_and_cancelled_startup_leave_a_reusable_idle_recorder",
        module_path!()
            .split_once("::")
            .context("Missing test module")?
            .1
    );
    for case in ["missing-home", "missing-model", "cancel"] {
        let directory = tempfile::tempdir()?;
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &test, "--nocapture"])
            .env(CASE, case)
            .env("HOME", directory.path())
            .env_remove("WORKLOG_AUDIO_FIXTURE");
        if case == "missing-home" {
            command.env_remove("HOME");
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Startup case {case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn fixture_ready_clears_startup_and_plays_its_cue_only_once() -> Result<()> {
    let (mut session, tx, _) = session();
    session.readiness = Readiness::new(&["fixture"]);
    let mut recording = Recording::Running(session);
    assert!(recording.is_starting());
    tx.send(AudioEvent::Ready)?;
    recording.poll();
    assert!(!recording.is_starting());
    assert!(recording.take_on_air_cue());
    tx.send(AudioEvent::Ready)?;
    recording.poll();
    assert!(!recording.take_on_air_cue());
    recording.stop();
    drain(&mut recording);
    Ok(())
}
