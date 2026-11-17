use super::*;
use crate::local_audio::canned::{Clock, Fault, Host};
use cpal::SampleFormat;

#[test]
fn public_system_check_uses_the_configured_unit_dependency() -> Result<()> {
    let mut p = Permissions::default();
    p.check_system_audio("Canned device".into());
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.system_audio == AudioCheck::Checking && Instant::now() < deadline {
        p.poll(false);
        std::thread::yield_now();
    }
    assert_eq!(p.system_audio, AudioCheck::Verified);
    Ok(())
}

#[test]
fn permission_actions_call_the_os_boundary_and_report_native_failures() -> Result<()> {
    use super::permission_os::{State, with_state};
    for (native, expected) in [
        (0, Access::NotRequested),
        (1, Access::Restricted),
        (2, Access::Denied),
        (3, Access::Granted),
        (99, Access::Unknown),
    ] {
        let (result, state) = with_state(
            State {
                microphone: native,
                ..Default::default()
            },
            || -> Result<()> {
                assert_eq!(microphone_status(), expected);
                request_microphone();
                open_privacy("Privacy_Microphone")?;
                Ok(())
            },
        );
        result?;
        assert_eq!(state.requests, 1);
        assert_eq!(
            state.urls,
            ["x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"]
        );
    }
    let (result, _) = with_state(
        State {
            opened: false,
            ..Default::default()
        },
        || open_privacy("Privacy_Accessibility"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("could not open Privacy")
    );
    let (result, _) = with_state(
        State {
            error: Some("Canned OS failure".into()),
            ..Default::default()
        },
        || open_privacy("Privacy_AudioCapture"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Canned OS failure")
    );
    Ok(())
}

#[test]
fn quiet_quantized_input_does_not_count_as_sound_and_silence_checks_wait_the_full_window()
-> Result<()> {
    let mut host = Host::new(SampleFormat::I16, Fault::None);
    host.device.amplitude = 2. / 32768.;
    let clock = Clock::default();
    assert_eq!(
        check_output_with_host(host, &clock, "", &AtomicBool::new(false))?,
        Some(false)
    );
    assert_eq!(clock.elapsed(), Duration::from_secs(8));
    Ok(())
}

#[test]
fn dropping_permissions_cancels_pending_work_and_each_check_has_a_fresh_generation() {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut p = Permissions::default();
    p.cancel = Some(cancel.clone());
    drop(p);
    assert!(cancel.load(Ordering::Relaxed));
    let mut p = Permissions::default();
    let before = p.generation;
    p.check_system_audio_with("Canned".into(), |_, _| Ok(Some(true)));
    assert_ne!(
        p.generation, before,
        "A new worker reused an earlier check's identity"
    );
}

#[test]
fn permissions_poll_canned_os_results_without_duplicate_inflight_probes() -> Result<()> {
    let mut p = Permissions::default();
    let (entered, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    assert!(p.poll_with(
        true,
        || Access::Granted,
        move || {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(true)
        }
    ));
    started.recv_timeout(Duration::from_secs(2))?;
    assert_eq!(p.microphone, Access::Granted);
    assert!(!p.poll_with(
        true,
        || panic!("Duplicate microphone probe"),
        || panic!("Duplicate accessibility probe")
    ));
    release.send(())?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.accessibility.is_none() && Instant::now() < deadline {
        p.poll(false);
        std::thread::yield_now();
    }
    assert_eq!(p.accessibility, Some(true));
    p.last_probe = Some(Instant::now());
    assert!(!p.poll_with(
        true,
        || panic!("Permission probe was not throttled"),
        || panic!("Permission probe was not throttled")
    ));
    p.refresh();
    p.poll_with(
        true,
        || Access::Denied,
        || anyhow::bail!("Canned permission failure"),
    );
    while p.error.is_none() && Instant::now() < deadline {
        p.poll(false);
        std::thread::yield_now();
    }
    assert!(
        p.error
            .as_deref()
            .is_some_and(|e| e.contains("Canned permission failure"))
    );
    assert_eq!(p.microphone, Access::Denied);
    Ok(())
}

#[test]
fn system_audio_check_can_retry_after_canned_failure_and_cancel_an_old_completion() -> Result<()> {
    let mut p = Permissions::default();
    let (release, gate) = mpsc::channel();
    p.check_system_audio_with("Old output".into(), move |selected, _| {
        assert_eq!(selected, "Old output");
        gate.recv().unwrap();
        Ok(Some(true))
    });
    assert_eq!(p.system_audio, AudioCheck::Checking);
    p.check_system_audio_with("Duplicate".into(), |_, _| {
        panic!("Duplicate loopback check")
    });
    p.cancel_check();
    p.check_system_audio_with("New output".into(), |selected, _| {
        assert_eq!(selected, "New output");
        anyhow::bail!("New output unavailable")
    });
    release.send(())?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.system_audio == AudioCheck::Checking && Instant::now() < deadline {
        p.poll(false);
        std::thread::yield_now();
    }
    assert!(
        matches!(&p.system_audio, AudioCheck::Failed(error) if error.contains("New output unavailable"))
    );
    p.check_system_audio_with("Canned device".into(), |selected, cancel| {
        check_output_with_host(
            Host::new(SampleFormat::F32, Fault::None),
            &Clock::default(),
            selected,
            cancel,
        )
    });
    while p.system_audio == AudioCheck::Checking && Instant::now() < deadline {
        p.poll(false);
        std::thread::yield_now();
    }
    assert_eq!(p.system_audio, AudioCheck::Verified);
    Ok(())
}

#[test]
fn loopback_checks_distinguish_sound_silence_and_cancellation_for_both_sample_formats() -> Result<()>
{
    for format in [SampleFormat::F32, SampleFormat::I16] {
        for selected in ["", crate::audio_settings::SYSTEM_DEFAULT, "Canned device"] {
            for fault in [Fault::None, Fault::Silent, Fault::NoCallbacks] {
                let host = Host::new(format, fault);
                let audit = host.device.audit.clone();
                assert_eq!(
                    check_output_with_host(
                        host,
                        &Clock::default(),
                        selected,
                        &AtomicBool::new(false)
                    )?,
                    Some(fault == Fault::None)
                );
                assert_eq!(audit.drops.load(Ordering::Relaxed), 1);
            }
        }
        assert_eq!(
            check_output_with_host(
                Host::new(format, Fault::None),
                &Clock::default(),
                "",
                &AtomicBool::new(true)
            )?,
            None
        );
    }
    Ok(())
}

#[test]
fn loopback_device_failures_are_actionable_and_never_mark_permission_verified() {
    for format in [SampleFormat::F32, SampleFormat::I16] {
        for (fault, expected) in [
            (Fault::Enumerate, "enumeration"),
            (Fault::Config, "configuration"),
            (Fault::Build, "build"),
            (Fault::Play, "play"),
            (Fault::Callback, "callback"),
        ] {
            let error = check_output_with_host(
                Host::new(format, fault),
                &Clock::default(),
                "Canned device",
                &AtomicBool::new(false),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains(expected), "{fault:?}: {error}");
        }
    }
    let mut missing = Host::new(SampleFormat::F32, Fault::None);
    missing.missing = true;
    assert!(
        check_output_with_host(missing, &Clock::default(), "", &AtomicBool::new(false))
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
    assert!(
        check_output_with_host(
            Host::new(SampleFormat::U16, Fault::None),
            &Clock::default(),
            "",
            &AtomicBool::new(false)
        )
        .unwrap_err()
        .to_string()
        .contains("sample format is not supported")
    );
}
