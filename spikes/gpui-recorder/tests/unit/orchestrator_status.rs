use super::*;

#[test]
fn requested_phases_preserve_process_metadata_and_the_other_sensor() {
    let cases = [
        (Phase::Stopped, Phase::Starting, Phase::Stopped),
        (Phase::Starting, Phase::Starting, Phase::Stopping),
        (Phase::Running, Phase::Running, Phase::Stopping),
        (Phase::Recovering, Phase::Recovering, Phase::Stopping),
        (Phase::Stopping, Phase::Stopping, Phase::Stopping),
        (Phase::Failed, Phase::Starting, Phase::Stopping),
    ];
    for (sensor, other) in [
        (SensorId::Audio, SensorId::Activity),
        (SensorId::Activity, SensorId::Audio),
    ] {
        for (before, start, stop) in cases {
            let original = Status {
                phase: before,
                pid: Some(42),
                error: Some("Preserved diagnosis".into()),
                generation: 7,
            };
            let independent = Status {
                phase: Phase::Running,
                pid: Some(9001),
                error: None,
                generation: 99,
            };
            for (change, expected_phase) in [
                (apply_start_request as fn(&mut Status), start),
                (apply_stop_request as fn(&mut Status), stop),
            ] {
                let states = Mutex::new(BTreeMap::from([
                    (sensor, original.clone()),
                    (other, independent.clone()),
                ]));
                update_status(&states, sensor, change);
                let mut expected = original.clone();
                expected.phase = expected_phase;
                assert_eq!(
                    *states.lock().unwrap(),
                    BTreeMap::from([(sensor, expected), (other, independent.clone())])
                );
            }
        }
    }
}

#[test]
fn status_updates_create_missing_entries_and_skip_a_poisoned_map_without_running_the_update() {
    let states = Mutex::new(BTreeMap::new());
    let original = Status {
        phase: Phase::Running,
        pid: Some(42),
        error: Some("Keep root cause".into()),
        generation: 7,
    };
    update_status(&states, SensorId::Audio, |state| {
        assert_eq!(*state, Status::default());
        *state = original.clone();
    });
    let panic = std::panic::catch_unwind(|| {
        update_status(&states, SensorId::Audio, |_| {
            panic!("Canned status writer failure")
        });
    });
    assert!(panic.is_err());
    assert!(states.is_poisoned());
    let called = std::cell::Cell::new(false);
    for sensor in [SensorId::Audio, SensorId::Activity] {
        update_status(&states, sensor, |_| called.set(true));
    }
    assert!(!called.get());
    states.clear_poison();
    assert_eq!(
        *states.lock().unwrap(),
        BTreeMap::from([(SensorId::Audio, original.clone())])
    );
    update_status(&states, SensorId::Activity, apply_start_request);
    assert_eq!(
        *states.lock().unwrap(),
        BTreeMap::from([
            (SensorId::Audio, original),
            (
                SensorId::Activity,
                Status {
                    phase: Phase::Starting,
                    ..Default::default()
                }
            ),
        ])
    );
}
