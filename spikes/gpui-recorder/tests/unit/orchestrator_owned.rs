use super::*;
use std::{
    cell::{Cell, RefCell},
    io,
    os::unix::process::ExitStatusExt,
    process::ExitStatus,
};

struct Process {
    outcome: io::Result<Option<ExitStatus>>,
    polls: Cell<usize>,
    ids: Cell<usize>,
}
impl SensorProcess for Process {
    fn id(&self) -> u32 {
        self.ids.set(self.ids.get() + 1);
        42
    }
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.polls.set(self.polls.get() + 1);
        std::mem::replace(&mut self.outcome, Ok(None))
    }
}
fn process(outcome: io::Result<Option<ExitStatus>>) -> Option<Process> {
    Some(Process {
        outcome,
        polls: Cell::new(0),
        ids: Cell::new(0),
    })
}
fn prior_status() -> Status {
    Status {
        phase: Phase::Running,
        pid: Some(41),
        error: Some("Previous diagnostic".into()),
        generation: 3,
    }
}
fn timing(now: Instant, failures: u32) -> WorkerTiming {
    WorkerTiming {
        retry: now + Duration::from_secs(30),
        failures,
        last_heartbeat: now - Duration::from_secs(9),
    }
}

#[test]
fn missing_or_unpollable_children_preserve_status_and_retry_without_rpc() {
    let now = Instant::now();
    for desired in [false, true] {
        for mut child in [
            None,
            process(Err(io::Error::other("Canned child polling failure"))),
        ] {
            let states = Mutex::new(BTreeMap::from([(SensorId::Audio, prior_status())]));
            let mut clock = timing(now, 3);
            let retry = clock.retry;
            let heartbeat = clock.last_heartbeat;
            let owned = child.is_some();
            poll_owned_sensor(
                &mut child,
                WorkerContext {
                    sensor: SensorId::Audio,
                    desired,
                    generation: 7,
                    states: &states,
                },
                &mut clock,
                || panic!("No clock update without a successful observation"),
                || panic!("An unpollable child must not receive status RPC"),
                || panic!("An unpollable child must not receive stop RPC"),
            );
            assert_eq!(
                *states.lock().unwrap(),
                BTreeMap::from([(SensorId::Audio, prior_status())])
            );
            assert_eq!(clock.failures, 3);
            assert_eq!(clock.retry, retry);
            assert_eq!(clock.last_heartbeat, heartbeat);
            assert_eq!(child.is_some(), owned);
            if let Some(worker) = &child {
                assert_eq!(worker.polls.get(), 1);
                assert_eq!(worker.ids.get(), 0);
            }
        }
    }
}

#[test]
fn exits_release_the_child_and_back_off_only_when_restart_is_requested() {
    let now = Instant::now();
    for (sensor, other) in [
        (SensorId::Audio, SensorId::Activity),
        (SensorId::Activity, SensorId::Audio),
    ] {
        for desired in [false, true] {
            for raw_exit in [0, 256] {
                for (failures, backoff) in [(0, 2), (3, 16), (9, 16)] {
                    let mut child = process(Ok(Some(ExitStatus::from_raw(raw_exit))));
                    let states = Mutex::new(BTreeMap::from([
                        (sensor, prior_status()),
                        (other, prior_status()),
                    ]));
                    let mut clock = timing(now, failures);
                    let retry = clock.retry;
                    let heartbeat = clock.last_heartbeat;
                    let clock_calls = Cell::new(0);
                    poll_owned_sensor(
                        &mut child,
                        WorkerContext {
                            sensor,
                            desired,
                            generation: 7,
                            states: &states,
                        },
                        &mut clock,
                        || {
                            clock_calls.set(clock_calls.get() + 1);
                            now
                        },
                        || panic!("Exited child must not receive status RPC"),
                        || panic!("Exited child must not receive stop RPC"),
                    );
                    assert!(child.is_none());
                    assert_eq!(clock.failures, failures + u32::from(desired));
                    assert_eq!(
                        clock.retry,
                        if desired {
                            now + Duration::from_secs(backoff)
                        } else {
                            retry
                        }
                    );
                    assert_eq!(clock.last_heartbeat, heartbeat);
                    assert_eq!(clock_calls.get(), usize::from(desired));
                    let expected = Status {
                        phase: if desired {
                            Phase::Recovering
                        } else {
                            Phase::Stopped
                        },
                        pid: None,
                        error: (raw_exit != 0).then(|| {
                            format!(
                                "{} sensor exited: {}",
                                sensor.name(),
                                ExitStatus::from_raw(raw_exit)
                            )
                        }),
                        generation: 7,
                    };
                    assert_eq!(
                        *states.lock().unwrap(),
                        BTreeMap::from([(sensor, expected), (other, prior_status())])
                    );
                }
            }
        }
    }
}

#[test]
fn running_children_stop_before_polling_and_only_success_refreshes_heartbeat() {
    let now = Instant::now();
    for (sensor, other) in [
        (SensorId::Audio, SensorId::Activity),
        (SensorId::Activity, SensorId::Audio),
    ] {
        for desired in [false, true] {
            for succeeds in [false, true] {
                let mut child = process(Ok(None));
                let states = Mutex::new(BTreeMap::from([
                    (sensor, prior_status()),
                    (other, prior_status()),
                ]));
                let mut clock = timing(now, 3);
                let retry = clock.retry;
                let heartbeat = clock.last_heartbeat;
                let operations = RefCell::new(Vec::new());
                let remote = Status {
                    phase: Phase::Stopping,
                    pid: Some(999),
                    error: Some("Device reconnecting".into()),
                    generation: 999,
                };
                poll_owned_sensor(
                    &mut child,
                    WorkerContext {
                        sensor,
                        desired,
                        generation: 7,
                        states: &states,
                    },
                    &mut clock,
                    || {
                        operations.borrow_mut().push("clock");
                        now
                    },
                    || {
                        operations.borrow_mut().push("status");
                        if succeeds {
                            Ok(remote.clone())
                        } else {
                            anyhow::bail!("Canned transient RPC failure")
                        }
                    },
                    || {
                        operations.borrow_mut().push("stop");
                    },
                );
                let mut expected_operations = Vec::new();
                if !desired {
                    expected_operations.push("stop");
                }
                expected_operations.push("status");
                if succeeds {
                    expected_operations.push("clock");
                }
                assert_eq!(*operations.borrow(), expected_operations);
                let mut expected = prior_status();
                if succeeds {
                    expected = remote;
                    expected.pid = Some(42);
                    expected.generation = 7;
                }
                assert_eq!(
                    *states.lock().unwrap(),
                    BTreeMap::from([(sensor, expected), (other, prior_status())])
                );
                assert_eq!(clock.retry, retry);
                assert_eq!(clock.failures, 3);
                assert_eq!(clock.last_heartbeat, if succeeds { now } else { heartbeat });
                let worker = child.as_ref().unwrap();
                assert_eq!(worker.polls.get(), 1);
                assert_eq!(worker.ids.get(), usize::from(succeeds));
            }
        }
    }
}

#[test]
fn a_polling_error_can_recover_on_the_next_observation_of_the_same_process() {
    let now = Instant::now();
    let mut child = process(Err(io::Error::other("Temporary wait failure")));
    let states = Mutex::new(BTreeMap::from([(SensorId::Audio, prior_status())]));
    let mut clock = timing(now, 0);
    for attempt in 0..2 {
        poll_owned_sensor(
            &mut child,
            WorkerContext {
                sensor: SensorId::Audio,
                desired: true,
                generation: 8,
                states: &states,
            },
            &mut clock,
            || now,
            || Ok(Status::default()),
            || panic!("No stop requested"),
        );
        assert!(child.is_some());
        assert_eq!(child.as_ref().unwrap().polls.get(), attempt + 1);
        if attempt == 0 {
            assert_eq!(states.lock().unwrap()[&SensorId::Audio], prior_status());
        }
    }
    assert_eq!(
        states.lock().unwrap()[&SensorId::Audio],
        Status {
            pid: Some(42),
            generation: 8,
            ..Default::default()
        }
    );
    assert_eq!(clock.failures, 0);
    assert_eq!(clock.last_heartbeat, now);
}
