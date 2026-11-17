use super::*;
use canned::{Clock, Fault, Host};

fn options(directory: Option<PathBuf>) -> CaptureOptions {
    CaptureOptions {
        transcribe: true,
        model: ModelChoice::Nemotron,
        audio_directory: directory,
        retain_audio: true,
        microphone_muted: false,
    }
}

fn until_event(
    received: &mpsc::Receiver<AudioEvent>,
    mut check: impl FnMut(&AudioEvent) -> bool,
) -> Result<Vec<AudioEvent>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = vec![];
    loop {
        let event = received.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        let done = check(&event);
        events.push(event);
        if done {
            return Ok(events);
        }
    }
}

#[test]
fn complete_capture_pipeline_handles_two_sources_flush_switch_and_shutdown_with_canned_dependencies()
-> Result<()> {
    let server = canned_speech::Server::start()?;
    let directory = tempfile::tempdir()?;
    let mut host = Host::new(cpal::SampleFormat::F32, Fault::None);
    host.device.sample_count = 9600; // 100 ms of stereo input at 48 kHz.
    let audit = host.device.audit.clone();
    let (events, received) = mpsc::channel();
    let mut capture = Capture::start_with_host(
        server.port,
        vec![
            ("microphone".into(), false, "".into()),
            ("system audio".into(), true, "".into()),
        ],
        options(Some(directory.path().to_owned())),
        events,
        move || host.clone(),
    );
    assert!(!capture.finished());
    let mut live_sources = std::collections::BTreeSet::new();
    until_event(&received, |event| {
        if let AudioEvent::Partial { source, .. } = event {
            live_sources.insert(source.clone());
        }
        live_sources.len() == 2
    })?;
    assert!(server.bytes.load(Ordering::Relaxed) > 0);
    assert_eq!(capture.flush(), 1);
    let mut flushed = std::collections::BTreeSet::new();
    let finals = until_event(&received, |event| {
        if let AudioEvent::Flushed {
            source,
            generation: 1,
        } = event
        {
            flushed.insert(source.clone());
        }
        flushed.len() == 2
    })?;
    assert_eq!(
        finals
            .iter()
            .filter(|e| matches!(e, AudioEvent::Transcript(_)))
            .count(),
        2
    );
    assert_eq!(capture.set_device(false, "Canned device"), Some(1));
    assert_eq!(capture.set_device(false, "Canned device"), None);
    until_event(
        &received,
        |event| matches!(event, AudioEvent::DeviceReady { source, generation: 1 } if source == "microphone"),
    )?;
    capture.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(capture.finished(), "Capture workers did not finish");
    assert!(
        received
            .try_iter()
            .all(|e| !matches!(e, AudioEvent::Error(_)))
    );
    assert_eq!(audit.plays.load(Ordering::Relaxed), 3);
    assert_eq!(audit.drops.load(Ordering::Relaxed), 3);
    Ok(())
}

#[test]
fn an_empty_capture_has_no_workers_or_device_side_effects() {
    let (events, _) = mpsc::channel();
    let mut capture = Capture::start(0, vec![], options(None), events);
    assert!(capture.finished());
    assert_eq!(capture.flush(), 1);
    assert_eq!(capture.set_device(false, "Missing"), None);
    capture.stop();
    assert!(capture.finished());
}

fn finish(capture: &mut Capture) {
    capture.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(capture.finished());
}

#[test]
fn model_startup_failures_never_open_a_device_and_keep_the_diagnostic() -> Result<()> {
    let server = canned_speech::Server::with_reply(canned_speech::Reply::StartupError)?;
    let directory = tempfile::tempdir()?;
    let host = Host::new(cpal::SampleFormat::F32, Fault::None);
    let audit = host.device.audit.clone();
    let (events, received) = mpsc::channel();
    let mut capture = Capture::start_with_host(
        server.port,
        vec![("microphone".into(), false, "".into())],
        options(Some(directory.path().to_owned())),
        events,
        move || host.clone(),
    );
    let result = until_event(&received, |e| matches!(e, AudioEvent::Error(_)));
    finish(&mut capture);
    let events = result?;
    assert!(events.iter().any(
        |e| matches!(e, AudioEvent::Error(error) if error.contains("Canned model startup failure"))
    ));
    assert_eq!(audit.plays.load(Ordering::Relaxed), 0);
    assert!(
        std::fs::read_to_string(directory.path().join("capture-diagnostics.jsonl"))?
            .contains("source-stopped")
    );
    Ok(())
}

#[test]
fn transient_device_failure_retries_and_a_permission_failure_waits_for_a_device_change()
-> Result<()> {
    for failure in [Fault::Build, Fault::PermissionDenied] {
        let server = canned_speech::Server::start()?;
        let calls = Arc::new(AtomicUsize::new(0));
        let requested = calls.clone();
        let (events, received) = mpsc::channel();
        let mut capture = Capture::start_with_host(
            server.port,
            vec![("microphone".into(), false, "".into())],
            options(None),
            events,
            move || {
                let mut host = Host::new(
                    cpal::SampleFormat::F32,
                    if requested.fetch_add(1, Ordering::Relaxed) == 0 {
                        failure
                    } else {
                        Fault::None
                    },
                );
                host.device.sample_count = 9600; // 100 ms of stereo input at 48 kHz.
                host
            },
        );
        let status = until_event(&received, |e| {
            if failure == Fault::Build {
                matches!(e, AudioEvent::Recovering { .. })
            } else {
                matches!(e, AudioEvent::Error(_))
            }
        });
        if status.is_err() {
            finish(&mut capture);
        }
        status?;
        if failure == Fault::PermissionDenied {
            assert_eq!(
                calls.load(Ordering::Relaxed),
                1,
                "Permission errors retried without a device change"
            );
            assert_eq!(capture.set_device(false, "Canned device"), Some(1));
        }
        let result = until_event(&received, |e| matches!(e, AudioEvent::Partial { .. }));
        finish(&mut capture);
        result?;
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
    Ok(())
}

#[test]
fn transcription_failures_stop_and_join_the_device_without_losing_retained_audio() -> Result<()> {
    let server = canned_speech::Server::with_reply(canned_speech::Reply::AudioError)?;
    let directory = tempfile::tempdir()?;
    let mut host = Host::new(cpal::SampleFormat::I16, Fault::None);
    host.device.sample_count = 9600; // 100 ms of stereo input at 48 kHz.
    let audit = host.device.audit.clone();
    let (events, received) = mpsc::channel();
    let mut capture = Capture::start_with_host(
        server.port,
        vec![("microphone".into(), false, "".into())],
        options(Some(directory.path().to_owned())),
        events,
        move || host.clone(),
    );
    let result = until_event(&received, |e| matches!(e, AudioEvent::Error(_)));
    finish(&mut capture);
    assert!(result?.iter().any(
        |e| matches!(e, AudioEvent::Error(error) if error.contains("Canned transcription failure"))
    ));
    assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
    assert!(
        std::fs::read_dir(directory.path())?
            .filter_map(|e| e.ok())
            .any(|e| e.path().extension().is_some_and(|x| x == "opus"))
    );
    Ok(())
}

#[test]
fn canned_devices_forward_resampled_audio_and_keep_raw_audio_through_stop() -> Result<()> {
    for output in [false, true] {
        for format in [cpal::SampleFormat::F32, cpal::SampleFormat::I16] {
            for fault in [Fault::None, Fault::Silent, Fault::Glitch] {
                let dir = tempfile::tempdir()?;
                let host = Host::new(format, fault);
                let audit = host.device.audit.clone();
                let clock = Clock::default();
                let selection = DeviceSelection::new(String::new());
                selection.state.lock().unwrap().0 = 7;
                let stop = AtomicBool::new(false);
                let driver_stop = AtomicBool::new(false);
                let muted = Arc::new(AtomicBool::new(false));
                let retaining = Arc::new(AtomicBool::new(true));
                let levels = Arc::new(Levels::default());
                let queued = Arc::new(AtomicUsize::new(0));
                let (packets, receive) = mpsc::channel();
                let (events, received) = mpsc::channel();
                let spool = crate::audio_queue::Spool::new(0); // Also exercise disk backlog delivery.
                let options = options(Some(dir.path().to_owned()));
                thread::scope(|scope| -> Result<()> {
                    let worker = scope.spawn(|| {
                        capture_selected(
                            host,
                            &clock,
                            if output { "system audio" } else { "microphone" },
                            output,
                            "",
                            7,
                            &selection,
                            &options,
                            &stop,
                            &driver_stop,
                            &muted,
                            &retaining,
                            &levels,
                            &queued,
                            None,
                            &packets,
                            &events,
                            &spool,
                        )
                    });
                    let result = (|| -> Result<()> {
                        assert!(matches!(
                            receive.recv_timeout(Duration::from_secs(2))?,
                            DevicePacket::Boundary(_)
                        ));
                        let packet = receive.recv_timeout(Duration::from_secs(2))?;
                        let DevicePacket::Samples(audio) = packet else {
                            bail!("Missing audio packet")
                        };
                        let bytes = audio.read()?;
                        assert!(!bytes.is_empty());
                        assert!(bytes.chunks_exact(2).all(|sample| {
                            let value = i16::from_le_bytes([sample[0], sample[1]]);
                            if fault == Fault::Silent {
                                value == 0
                            } else {
                                (value - 8192).abs() <= 3
                            }
                        }));
                        Ok(())
                    })();
                    stop.store(true, Ordering::Relaxed);
                    let capture = worker
                        .join()
                        .map_err(|_| anyhow::anyhow!("Capture panicked"))?;
                    result?;
                    capture
                })?;
                assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
                assert_eq!(queued.load(Ordering::Relaxed), 0);
                assert!(
                    received
                        .try_iter()
                        .any(|e| matches!(e, AudioEvent::DeviceReady { generation: 7, .. }))
                );
                let waves = std::fs::read_dir(dir.path())?
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "opus"))
                    .collect::<Vec<_>>();
                assert_eq!(waves.len(), 1);
                let prepared = crate::audio_archive::prepare_wav(&waves[0].path())?;
                let mut wave = hound::WavReader::open(prepared.path())?;
                assert_eq!(wave.spec().sample_rate, 16_000);
                assert_eq!(wave.spec().channels, 1);
                let retained = wave
                    .samples::<i16>()
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(retained.len(), 42);
                if fault == Fault::Silent {
                    assert!(retained.iter().all(|sample| *sample == 0));
                }
                if fault == Fault::Glitch {
                    let diagnostic =
                        std::fs::read_to_string(dir.path().join("capture-diagnostics.jsonl"))?;
                    assert!(diagnostic.contains("device-glitch"));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn capture_device_errors_and_missing_callbacks_propagate_without_waiting_on_hardware() -> Result<()>
{
    for output in [false, true] {
        for fault in [
            Fault::Enumerate,
            Fault::Config,
            Fault::Build,
            Fault::Play,
            Fault::Callback,
        ] {
            let host = Host::new(cpal::SampleFormat::F32, fault);
            let clock = Clock::default();
            let (packets, _rx) = mpsc::channel();
            let (events, _rx) = mpsc::channel();
            let result = capture_selected(
                host,
                &clock,
                "microphone",
                output,
                "Canned device",
                0,
                &DeviceSelection::new("Canned device".into()),
                &options(None),
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                &Arc::default(),
                &Arc::default(),
                &Arc::default(),
                &Arc::default(),
                None,
                &packets,
                &events,
                &crate::audio_queue::Spool::new(1024),
            );
            assert!(result.is_err(), "{fault:?} was ignored");
        }
    }
    let mut clock = Clock::default();
    clock.step = Duration::from_secs(11);
    let (packets, _rx) = mpsc::channel();
    let (events, _rx) = mpsc::channel();
    let result = capture_selected(
        Host::new(cpal::SampleFormat::F32, Fault::NoCallbacks),
        &clock,
        "microphone",
        false,
        "",
        0,
        &DeviceSelection::new("".into()),
        &options(None),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        &Arc::default(),
        &Arc::default(),
        &Arc::default(),
        &Arc::default(),
        None,
        &packets,
        &events,
        &crate::audio_queue::Spool::new(1024),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("stopped delivering callbacks")
    );
    Ok(())
}

#[test]
fn capture_rejects_unknown_formats_missing_devices_and_oversized_callback_buffers() {
    for (format, missing, oversized, expected) in [
        (
            cpal::SampleFormat::U16,
            false,
            false,
            "Unsupported device sample format",
        ),
        (cpal::SampleFormat::F32, true, false, "no longer available"),
        (
            cpal::SampleFormat::F32,
            false,
            true,
            "Audio buffer overflow",
        ),
    ] {
        let mut host = Host::new(format, Fault::None);
        host.missing = missing;
        if oversized {
            host.device.sample_count = 48_000 * 2 * 35 + 1;
        }
        let (packets, _rx) = mpsc::channel();
        let (events, _rx) = mpsc::channel();
        let error = capture_selected(
            host,
            &Clock::default(),
            "microphone",
            false,
            "",
            0,
            &DeviceSelection::new("".into()),
            &options(None),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
            None,
            &packets,
            &events,
            &crate::audio_queue::Spool::new(1024),
        )
        .unwrap_err();
        if missing {
            assert!(
                error
                    .downcast_ref::<cpal::Error>()
                    .is_some_and(|e| e.kind() == cpal::ErrorKind::DeviceNotAvailable)
            );
        } else {
            assert!(error.to_string().contains(expected), "{error:#}");
        }
    }
}

#[test]
fn diagnostic_rotation_retains_the_previous_error_history() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let log = directory.path().join("capture-diagnostics.jsonl");
    std::fs::write(&log, "x".repeat(1024 * 1024 + 1))?;
    capture_diagnostic(
        &options(Some(directory.path().to_owned())),
        "microphone",
        "device",
        "Disconnected",
    );
    assert!(
        directory
            .path()
            .join("capture-diagnostics.previous.jsonl")
            .exists()
    );
    let event: Value = serde_json::from_str(std::fs::read_to_string(log)?.trim())?;
    assert_eq!(event["error"], "Disconnected");
    assert_eq!(event["model"], "Nemotron");
    Ok(())
}

#[test]
fn a_poisoned_diagnostic_lock_does_not_panic_or_modify_existing_history() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let log = directory.path().join("capture-diagnostics.jsonl");
    let original = b"Previously recorded diagnostics\n";
    std::fs::write(&log, original)?;
    let lock = Mutex::new(());
    let panic = std::panic::catch_unwind(|| {
        let _guard = lock.lock().unwrap();
        panic!("Canned diagnostic writer panic");
    });
    assert!(panic.is_err());
    assert!(lock.is_poisoned());
    capture_diagnostic_with_lock(
        &options(Some(directory.path().to_owned())),
        "microphone",
        "device",
        "Disconnected",
        &lock,
    );
    assert_eq!(std::fs::read(&log)?, original);
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
    lock.clear_poison();
    capture_diagnostic_with_lock(
        &options(Some(directory.path().to_owned())),
        "microphone",
        "device",
        "Recovered writer",
        &lock,
    );
    let content = std::fs::read_to_string(&log)?;
    let lines = content.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    let event: Value = serde_json::from_str(lines[1])?;
    assert_eq!(event["error"], "Recovered writer");
    Ok(())
}

#[test]
fn a_panicked_device_worker_is_joined_and_reports_its_failure_without_hanging() -> Result<()> {
    let server = canned_speech::Server::start()?;
    let directory = tempfile::tempdir()?;
    let (events, received) = mpsc::channel();
    let mut capture = Capture::start_with_host::<Host>(
        server.port,
        vec![("microphone".into(), false, String::new())],
        options(Some(directory.path().to_owned())),
        events,
        || panic!("Canned device worker panic"),
    );
    let result = until_event(&received, |e| matches!(e, AudioEvent::Error(_)));
    finish(&mut capture);
    assert!(result?.iter().any(
        |e| matches!(e,AudioEvent::Error(error) if error.contains("Audio capture driver panicked"))
    ));
    let diagnostic = std::fs::read_to_string(directory.path().join("capture-diagnostics.jsonl"))?;
    assert!(diagnostic.contains("Audio capture driver stopped unexpectedly"));
    Ok(())
}

#[test]
fn preprocessing_retention_errors_reach_capture_and_release_the_device_stream() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let blocked = directory.path().join("not-a-directory");
    std::fs::write(&blocked, b"blocked")?;
    for format in [cpal::SampleFormat::F32, cpal::SampleFormat::I16] {
        let host = Host::new(format, Fault::None);
        let audit = host.device.audit.clone();
        let (packets, receive) = mpsc::channel();
        let (events, _events) = mpsc::channel();
        let result = capture_selected(
            host,
            &Clock::default(),
            "microphone",
            false,
            "",
            0,
            &DeviceSelection::new(String::new()),
            &options(Some(blocked.join("audio"))),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            &Arc::default(),
            &Arc::new(AtomicBool::new(true)),
            &Arc::default(),
            &Arc::default(),
            None,
            &packets,
            &events,
            &crate::audio_queue::Spool::new(1024),
        );
        let error = result.unwrap_err();
        assert!(
            error.to_string().to_lowercase().contains("directory"),
            "{error:#}"
        );
        assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
        assert!(
            receive
                .try_iter()
                .all(|packet| matches!(packet, DevicePacket::Boundary(_))),
            "Unretained audio was forwarded after storage failed"
        );
    }
    Ok(())
}

#[test]
fn i16_stream_construction_failure_is_returned_before_play_or_preprocessing() -> Result<()> {
    for output in [false, true] {
        let host = Host::new(cpal::SampleFormat::I16, Fault::Build);
        let audit = host.device.audit.clone();
        let (packets, _receive) = mpsc::channel();
        let (events, _received) = mpsc::channel();
        let error = capture_selected(
            host,
            &Clock::default(),
            "microphone",
            output,
            "",
            0,
            &DeviceSelection::new(String::new()),
            &options(None),
            &AtomicBool::new(false),
            &AtomicBool::new(false),
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
            &Arc::default(),
            None,
            &packets,
            &events,
            &crate::audio_queue::Spool::new(1024),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("Canned build failure"),
            "{error:#}"
        );
        assert_eq!(audit.plays.load(Ordering::Relaxed), 0);
        assert_eq!(audit.drops.load(Ordering::Relaxed), 0);
    }
    Ok(())
}

#[test]
fn an_unexpected_callback_disconnect_reports_the_pipeline_end_and_keeps_recorded_audio()
-> Result<()> {
    for format in [cpal::SampleFormat::F32, cpal::SampleFormat::I16] {
        for output in [false, true] {
            let directory = tempfile::tempdir()?;
            let mut host = Host::new(format, Fault::CallbackDisconnected);
            host.device.sample_count = 4800;
            let audit = host.device.audit.clone();
            let queued = Arc::new(AtomicUsize::new(0));
            let (packets, received) = mpsc::channel();
            let (events, _events) = mpsc::channel();
            let error = capture_selected(
                host,
                &Clock::default(),
                if output { "system audio" } else { "microphone" },
                output,
                "",
                0,
                &DeviceSelection::new("".into()),
                &options(Some(directory.path().to_owned())),
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                &Arc::default(),
                &Arc::new(AtomicBool::new(true)),
                &Arc::default(),
                &queued,
                None,
                &packets,
                &events,
                &crate::audio_queue::Spool::new(1024),
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("Audio preprocessing stopped before capture ended"),
                "{error:#}"
            );
            assert_eq!(audit.plays.load(Ordering::Relaxed), 1);
            assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
            assert_eq!(queued.load(Ordering::Relaxed), 0);
            let packets: Vec<_> = received.try_iter().collect();
            assert!(matches!(packets.first(), Some(DevicePacket::Boundary(_))));
            let forwarded =
                packets
                    .into_iter()
                    .try_fold(0usize, |total, packet| -> Result<usize> {
                        Ok(total
                            + match packet {
                                DevicePacket::Samples(bytes) => bytes.read()?.len(),
                                _ => 0,
                            })
                    })?;
            let recordings: Vec<_> = std::fs::read_dir(directory.path())?
                .collect::<std::io::Result<Vec<_>>>()?
                .into_iter()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "opus"))
                .collect();
            assert_eq!(recordings.len(), 1);
            let prepared = crate::audio_archive::prepare_wav(&recordings[0].path())?;
            let recorded = hound::WavReader::open(prepared.path())?;
            assert_eq!(recorded.duration() as usize * 2, forwarded);
            assert_eq!(forwarded, 1600);
        }
    }
    Ok(())
}

#[derive(Clone)]
struct RoutingHost {
    microphone: canned::Device,
    speakers: canned::Device,
    headphones: canned::Device,
    changed: Arc<AtomicBool>,
}
impl HostTrait for RoutingHost {
    type Device = canned::Device;
    type Devices = std::vec::IntoIter<Self::Device>;
    fn is_available() -> bool {
        true
    }
    fn devices(&self) -> std::result::Result<Self::Devices, cpal::Error> {
        Ok(vec![
            self.speakers.clone(),
            self.headphones.clone(),
            self.microphone.clone(),
        ]
        .into_iter())
    }
    fn default_input_device(&self) -> Option<Self::Device> {
        Some(self.microphone.clone())
    }
    fn default_output_device(&self) -> Option<Self::Device> {
        Some(if self.changed.load(Ordering::Relaxed) {
            self.headphones.clone()
        } else {
            self.speakers.clone()
        })
    }
}
#[test]
fn system_default_follows_headphones_without_restarting_microphone_but_explicit_devices_stay_pinned()
-> Result<()> {
    for explicit in [false, true] {
        let directory = tempfile::tempdir()?;
        let host = RoutingHost {
            microphone: Host::new(cpal::SampleFormat::F32, Fault::None).device,
            speakers: Host::new(cpal::SampleFormat::F32, Fault::None).device,
            headphones: Host::new(cpal::SampleFormat::F32, Fault::None).device,
            changed: Arc::new(AtomicBool::new(false)),
        };
        let (events, _received) = mpsc::channel();
        let mut settings = options(Some(directory.path().into()));
        settings.transcribe = false;
        let factory = host.clone();
        let mut capture = Capture::start_with_host(
            0,
            vec![
                ("microphone".into(), false, "".into()),
                (
                    "system audio".into(),
                    true,
                    if explicit {
                        "Canned device".into()
                    } else {
                        "".into()
                    },
                ),
            ],
            settings,
            events,
            move || factory.clone(),
        );
        let until = Instant::now() + Duration::from_secs(5);
        while host.speakers.audit.plays.load(Ordering::Relaxed) == 0
            || host.microphone.audit.plays.load(Ordering::Relaxed) == 0
        {
            anyhow::ensure!(Instant::now() < until, "Initial sources did not start");
            thread::sleep(Duration::from_millis(5));
        }
        host.changed.store(true, Ordering::Relaxed);
        if explicit {
            thread::sleep(Duration::from_millis(800));
            assert_eq!(host.headphones.audit.plays.load(Ordering::Relaxed), 0);
        } else {
            while host.headphones.audit.plays.load(Ordering::Relaxed) == 0 {
                anyhow::ensure!(
                    Instant::now() < until,
                    "System-default output stayed on old speakers"
                );
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(
            host.microphone.audit.plays.load(Ordering::Relaxed),
            1,
            "Unchanged microphone restarted"
        );
        assert_eq!(host.speakers.audit.plays.load(Ordering::Relaxed), 1);
        capture.stop();
        let until = Instant::now() + Duration::from_secs(3);
        while !capture.finished() {
            anyhow::ensure!(
                Instant::now() < until,
                "Route-change recording did not drain"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let wavs = std::fs::read_dir(directory.path())?
            .filter_map(std::result::Result::ok)
            .filter(|file| file.path().extension().is_some_and(|ext| ext == "opus"))
            .collect::<Vec<_>>();
        assert_eq!(wavs.len(), if explicit { 2 } else { 3 });
        for file in wavs {
            let prepared = crate::audio_archive::prepare_wav(&file.path())?;
            assert!(hound::WavReader::open(prepared.path())?.duration() > 0);
        }
    }
    Ok(())
}
