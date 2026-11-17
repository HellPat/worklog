use super::*;
use crate::local_audio::canned::{Clock, Fault, Host};
use cpal::SampleFormat;

#[test]
fn public_device_test_uses_the_configured_unit_dependency() -> Result<()> {
    let mut test = Tests::default();
    test.start(false, "Canned device".into());
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while test.busy() && std::time::Instant::now() < deadline {
        test.poll();
        std::thread::yield_now();
    }
    assert!(
        matches!(&test.state, State::Finished(text) if text.contains("Microphone test finished"))
    );
    Ok(())
}

#[test]
fn live_meter_reads_received_audio_and_drop_cancels_its_worker() {
    let mut test = Tests::default();
    test.levels.update(false, &[0.25; 16]);
    assert!((test.level() - 0.25).abs() < 0.001);
    let cancel = Arc::new(AtomicBool::new(false));
    test.cancel = Some(cancel.clone());
    drop(test);
    assert!(cancel.load(Ordering::Relaxed));
}

#[test]
fn output_probe_stops_at_its_deadline_even_when_checking_the_clock_takes_time() -> Result<()> {
    let mut clock = Clock::default();
    clock.step = Duration::from_millis(50);
    run_with_host(
        Host::new(SampleFormat::F32, Fault::None),
        &clock,
        true,
        "",
        &AtomicBool::new(false),
        Arc::default(),
    )?;
    assert!(
        clock.elapsed() <= Duration::from_millis(900),
        "Output test continued beyond its deadline"
    );
    Ok(())
}

#[test]
fn test_sound_has_two_ascending_notes_with_the_expected_cycle_counts() {
    let rate = 48_000;
    let samples = (0..rate)
        .map(|frame| tone(frame as usize, rate))
        .collect::<Vec<_>>();
    assert_eq!(
        samples[14_400], 0.,
        "The second note must start at zero phase"
    );
    let cycles = |from, to| {
        samples[from..to]
            .windows(2)
            .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
            .count()
    };
    assert!(
        (87..=89).contains(&cycles(2400, 12000)),
        "The first note must be A4 (440 Hz)"
    );
    assert!(
        (131..=133).contains(&cycles(14400, 24000)),
        "The second note must be E5 (660 Hz)"
    );
}

#[test]
fn device_test_workers_use_canned_io_and_a_cancelled_worker_cannot_replace_the_next_result()
-> Result<()> {
    let mut test = Tests::default();
    let (entered, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    test.start_with(
        false,
        "Old device".into(),
        move |output, selected, cancelled, _| {
            assert!(!output);
            assert_eq!(selected, "Old device");
            entered.send(()).unwrap();
            gate.recv().unwrap();
            assert!(cancelled.load(Ordering::Relaxed));
            finished.send(()).unwrap();
            Ok("Old result".into())
        },
    );
    started.recv_timeout(Duration::from_secs(2))?;
    assert!(test.busy());
    test.start_with(
        true,
        "New device".into(),
        move |output, selected, cancel, levels| {
            assert!(output);
            assert_eq!(selected, "New device");
            run_with_host(
                Host::new(SampleFormat::I16, Fault::None),
                &Clock::default(),
                output,
                "Canned device",
                cancel,
                levels,
            )
        },
    );
    release.send(())?;
    done.recv_timeout(Duration::from_secs(2))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while test.busy() && std::time::Instant::now() < deadline {
        test.poll();
        std::thread::yield_now();
    }
    assert!(matches!(&test.state, State::Finished(text) if text.starts_with("Test sound played")));
    assert!(test.output);
    Ok(())
}

#[test]
fn input_and_output_use_the_selected_device_and_process_both_native_sample_formats() -> Result<()> {
    for output in [false, true] {
        for format in [SampleFormat::F32, SampleFormat::I16] {
            for selected in ["", crate::audio_settings::SYSTEM_DEFAULT, "Canned device"] {
                let host = Host::new(format, Fault::None);
                let audit = host.device.audit.clone();
                let levels: Arc<crate::local_audio::Levels> = Arc::default();
                let result = run_with_host(
                    host,
                    &Clock::default(),
                    output,
                    selected,
                    &AtomicBool::new(false),
                    levels.clone(),
                )?;
                assert!(result.contains(if output {
                    "Test sound played"
                } else {
                    "Microphone test finished"
                }));
                assert_eq!(audit.plays.load(Ordering::Relaxed), 1);
                assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
                if output {
                    let samples = audit.output.lock().unwrap();
                    assert!(samples.iter().any(|x| x.abs() > 0.08));
                    assert!(samples.iter().all(|x| x.abs() <= 0.101));
                    assert!(samples.chunks_exact(2).all(|pair| pair[0] == pair[1]));
                    assert!(samples[57_600..].iter().all(|x| *x == 0.));
                } else {
                    assert!((levels.values().0 - 0.25).abs() < 0.001);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn device_failures_propagate_and_streams_are_released() {
    for output in [false, true] {
        for format in [SampleFormat::F32, SampleFormat::I16] {
            for (fault, expected) in [
                (Fault::Enumerate, "enumeration"),
                (Fault::Config, "configuration"),
                (Fault::Build, "build"),
                (Fault::Play, "play"),
                (Fault::Callback, "callback"),
                (Fault::NoCallbacks, "did not deliver audio"),
            ] {
                let host = Host::new(format, fault);
                let audit = host.device.audit.clone();
                let error = run_with_host(
                    host,
                    &Clock::default(),
                    output,
                    "Canned device",
                    &AtomicBool::new(false),
                    Arc::default(),
                )
                .unwrap_err()
                .to_string();
                assert!(error.contains(expected), "{format:?} {fault:?}: {error}");
                assert_eq!(
                    audit.drops.load(Ordering::Relaxed),
                    usize::from(matches!(
                        fault,
                        Fault::Play | Fault::Callback | Fault::NoCallbacks
                    ))
                );
            }
        }
        let mut missing = Host::new(SampleFormat::F32, Fault::None);
        missing.missing = true;
        for selected in ["", "Canned device"] {
            assert!(
                run_with_host(
                    missing.clone(),
                    &Clock::default(),
                    output,
                    selected,
                    &AtomicBool::new(false),
                    Arc::default()
                )
                .unwrap_err()
                .to_string()
                .contains("unavailable")
            );
        }
        assert!(
            run_with_host(
                Host::new(SampleFormat::U16, Fault::None),
                &Clock::default(),
                output,
                "",
                &AtomicBool::new(false),
                Arc::default()
            )
            .unwrap_err()
            .to_string()
            .contains("format is not supported")
        );
    }
}
