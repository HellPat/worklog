use super::*;

#[test]
fn temporary_snapshot_and_feed_failures_keep_the_cursor_and_deliver_recovered_speech_once()
-> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("recovery.sqlite");
    let store = crate::Store::open(&db)?;
    let now = chrono::Utc::now();
    let segment = crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: now,
        end: now + chrono::Duration::seconds(1),
        text: "Speech committed during storage recovery".into(),
    };
    let message = store.ingest_segment(&segment)?.unwrap();
    let _control = Endpoint::serve(&directory.path().join("control.sock"), |method, _| {
        Ok(if method == "sensors.list" {
            json!({"status":{"audio":{"phase":"running","pid":null,"error":null,"generation":1}}})
        } else {
            json!(true)
        })
    })?;
    let (mut client, commands, output) = Client::channels();
    let disconnect = Arc::new(Mutex::new(Some(client.commands.clone())));
    client.commands = mpsc::channel().0;
    let cursors = Arc::new(Mutex::new(Vec::new()));
    let observed = cursors.clone();
    let snapshots = Arc::new(AtomicUsize::new(0));
    let observed_snapshots = snapshots.clone();
    let _storage = Endpoint::serve(
        &directory.path().join("storage.sock"),
        move |method, params| match method {
            "live.snapshot" => {
                let call = observed_snapshots.fetch_add(1, Ordering::SeqCst);
                if call == 0 || call == 2 {
                    anyhow::bail!("Snapshot temporarily unavailable");
                }
                Ok(
                    json!({"audio":AudioLive{phase:Phase::Running,input:0.4,active:true,..Default::default()}}),
                )
            }
            "events.subscribe" => {
                let mut cursors = observed.lock().unwrap();
                cursors.push(params["cursor"].as_i64().unwrap());
                match cursors.len() {
                    1 | 3 => anyhow::bail!("Feed temporarily unavailable"),
                    2 => Ok(json!(Page {
                        cursor: 7,
                        changes: vec![protocol::Change {
                            seq: 7,
                            kind: "transcript".into(),
                            key: format!("message:{}", message.id),
                            operation: "insert".into(),
                            time: now.timestamp_millis(),
                        }]
                    })),
                    4 => {
                        disconnect.lock().unwrap().take();
                        Ok(json!(Page {
                            cursor: 7,
                            changes: vec![]
                        }))
                    }
                    _ => anyhow::bail!("Unexpected extra subscription"),
                }
            }
            _ => Ok(json!(true)),
        },
    )?;
    let clock = crate::local_audio::canned::Clock::default();
    worker_with(
        &db,
        commands,
        &output,
        client.latest.clone(),
        0,
        Some(directory.path().into()),
        &clock,
        |_| anyhow::bail!("Healthy host must not restart"),
    )?;
    let events = client.poll();
    assert_eq!(
        events.len(),
        2,
        "Recovery emitted a duplicate or a spurious error: {events:?}"
    );
    assert_eq!(
        events.iter().filter(|e| matches!(e, Event::Ready)).count(),
        1
    );
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Transcript(actual) if actual.id == segment.id && actual.text == segment.text)).count(), 1);
    assert_eq!(*cursors.lock().unwrap(), [0, 0, 7, 7]);
    assert_eq!(snapshots.load(Ordering::SeqCst), 4);
    assert_eq!(clock.elapsed(), Duration::from_millis(160));
    assert_eq!(client.input_level(), 0.4);
    assert!(client.audio_active());
    assert!(client.take_changed());
    assert!(!client.take_changed());
    assert!(client.poll().is_empty());
    Ok(())
}

#[test]
fn a_panicked_live_publisher_does_not_block_durable_updates_or_shutdown() -> Result<()> {
    let (mut client, _commands, updates) = Client::channels();
    let latest = client.latest.clone();
    let publisher = std::thread::spawn(move || {
        let _lock = latest.lock().unwrap();
        panic!("Canned live publisher failure");
    });
    assert!(publisher.join().is_err());
    assert!(client.latest.is_poisoned());
    updates.send(Update::Changed)?;
    updates.send(Update::Error("Storage reconnecting".into()))?;
    updates.send(Update::Closed)?;

    assert!(matches!(client.poll().as_slice(),
        [Event::ServiceError(message)] if message == "Storage reconnecting"));
    assert!(client.take_changed());
    assert!(!client.take_changed());
    assert!(client.closed());
    assert!(client.poll().is_empty());
    Ok(())
}

#[test]
fn live_snapshots_replace_queued_levels_and_report_problem_recovery_once() -> Result<()> {
    let (mut client, _commands, updates) = Client::channels();
    client.statuses.insert(
        SensorId::Audio,
        Status {
            phase: Phase::Running,
            ..Default::default()
        },
    );
    updates.send(Update::Live(AudioLive {
        phase: Phase::Running,
        input: 0.1,
        levels: [0.1; 5],
        problem: Some("microphone: reconnecting".into()),
        ..Default::default()
    }))?;
    let events = client.poll();
    assert!(
        matches!(events.as_slice(), [Event::Ready, Event::AudioProblem { previous: None, current: Some(message) }] if message == "microphone: reconnecting")
    );
    assert!(client.take_on_air_cue());
    {
        let mut latest = client.latest.lock().unwrap();
        latest.status = Some((
            0,
            [(
                SensorId::Audio,
                Status {
                    phase: Phase::Running,
                    ..Default::default()
                },
            )]
            .into(),
        ));
        latest.live = Some(AudioLive {
            phase: Phase::Running,
            input: 0.7,
            levels: [0.7; 5],
            active: true,
            switching_input: true,
            switching_output: true,
            drafts: vec![protocol::Draft {
                id: uuid::Uuid::new_v4(),
                source: "microphone".into(),
                time: 123,
                text: "fresh words".into(),
            }],
            ..Default::default()
        });
    }
    let events = client.poll();
    assert!(
        matches!(events.as_slice(), [Event::AudioProblem { previous:Some(message),current:None }] if message == "microphone: reconnecting")
    );
    assert_eq!(client.input_level(), 0.7);
    assert_eq!(client.levels(), [0.7; 5]);
    assert!(client.audio_active());
    assert!(client.switching_source(false));
    assert!(client.switching_source(true));
    assert_eq!(client.button_state(), ButtonState::Switching);
    assert_eq!(client.drafts()[0].text, "fresh words");
    assert!(!client.take_on_air_cue());
    assert!(client.poll().is_empty());
    client.statuses.clear();
    assert_eq!(client.input_level(), 0.);
    assert_eq!(client.levels(), [0.; 5]);
    assert!(!client.audio_active());
    Ok(())
}

#[test]
fn sensor_selection_starts_only_enabled_sources_and_stop_waits_for_acknowledgement() -> Result<()> {
    let (mut client, commands, updates) = Client::channels();
    let settings = AudioSettings::default();
    client.select(SensorId::Audio, false, &settings)?;
    client.select(SensorId::Activity, false, &settings)?;
    assert!(
        client
            .toggle(&settings, ModelChoice::ALL[0], Path::new("unused"))
            .unwrap_err()
            .to_string()
            .contains("at least one sensor")
    );
    assert!(commands.try_iter().next().is_none());
    client.select(SensorId::Activity, true, &settings)?;
    client.toggle(&settings, ModelChoice::ALL[0], Path::new("unused"))?;
    let sent = commands.try_recv()?;
    assert!(matches!(
        sent.command,
        Command::Start(SensorId::Activity, _)
    ));
    assert!(!client.set_devices(&settings));
    client.select(SensorId::Audio, true, &settings)?;
    assert!(matches!(
        commands.try_recv()?.command,
        Command::Start(SensorId::Audio, _)
    ));
    assert!(client.set_devices(&settings));
    assert!(matches!(
        commands.try_recv()?.command,
        Command::Configure(_)
    ));
    client.toggle(&settings, ModelChoice::ALL[0], Path::new("unused"))?;
    let stopped: Vec<_> = commands.try_iter().collect();
    assert_eq!(stopped.len(), 2);
    assert!(
        stopped
            .iter()
            .all(|e| matches!(e.command, Command::Stop(_)))
    );
    updates.send(Update::Status(
        client.revision,
        [
            (SensorId::Audio, Status::default()),
            (SensorId::Activity, Status::default()),
        ]
        .into(),
    ))?;
    client.poll();
    assert_eq!(client.button_state(), ButtonState::Idle);
    Ok(())
}

#[test]
fn comments_keep_their_time_and_body_and_disconnected_channels_report_failures() -> Result<()> {
    let (mut client, commands, updates) = Client::channels();
    client.comment(1234, "note at an exact time".into())?;
    let envelope = commands.try_recv()?;
    assert_eq!(envelope.revision, 0);
    assert!(
        matches!(envelope.command,Command::Comment(Durable::Comment {time:1234,body,..}) if body == "note at an exact time")
    );
    updates.send(Update::Error("Host unavailable".into()))?;
    assert!(
        matches!(client.poll().as_slice(),[Event::ServiceError(message)] if message == "Host unavailable")
    );
    drop(commands);
    assert!(client.comment(1, "not silently lost".into()).is_err());
    client.statuses.insert(
        SensorId::Audio,
        Status {
            phase: Phase::Running,
            ..Default::default()
        },
    );
    assert!(!client.set_devices(&AudioSettings::default()));
    assert!(
        client
            .select(SensorId::Activity, true, &AudioSettings::default())
            .is_err()
    );
    client.close();
    client.close();
    assert!(!client.closed());
    Ok(())
}

#[test]
fn worker_startup_deadline_and_launch_failure_are_bounded_without_real_waits() -> Result<()> {
    use crate::local_audio::canned::Clock;
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("db.sqlite");
    let (_client, commands, output) = Client::channels();
    let error = worker_with(
        &db,
        commands,
        &output,
        Arc::default(),
        0,
        Some(directory.path().into()),
        &Clock::default(),
        |_| anyhow::bail!("Launch refused"),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Launch refused");
    let _control = Endpoint::serve(&directory.path().join("control.sock"), |_, _| {
        Ok(json!(true))
    })?;
    let time = Clock::default();
    let (_client, commands, output) = Client::channels();
    let error = worker_with(
        &db,
        commands,
        &output,
        Arc::default(),
        0,
        Some(directory.path().into()),
        &time,
        |_| panic!("Host is already running"),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Storage startup timed out");
    assert_eq!(time.elapsed(), Duration::from_secs(60));
    assert!(!db.exists());
    Ok(())
}

#[test]
fn worker_reports_remote_command_errors_and_flushes_comments_before_close() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("db.sqlite");
    let store = crate::Store::open(&db)?;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let observed = calls.clone();
    let _control = Endpoint::serve(
        &directory.path().join("control.sock"),
        move |method, params| {
            observed.lock().unwrap().push((method.to_owned(), params));
            if method == "sensor.start" {
                anyhow::bail!("Microphone disconnected");
            }
            Ok(json!(true))
        },
    )?;
    let published = Arc::new(Mutex::new(Vec::new()));
    let observed = published.clone();
    let _storage = Endpoint::serve(
        &directory.path().join("storage.sock"),
        move |method, params| {
            if method == "events.publish" {
                observed.lock().unwrap().push(params);
                return Ok(json!({"committed":true}));
            }
            Ok(json!(true))
        },
    )?;
    let (mut client, commands, output) = Client::channels();
    client.toggle(
        &AudioSettings::default(),
        ModelChoice::ALL[0],
        Path::new("unused"),
    )?;
    client.statuses.insert(
        SensorId::Audio,
        Status {
            phase: Phase::Running,
            ..Default::default()
        },
    );
    assert!(client.set_devices(&AudioSettings::default()));
    client.stop();
    client.comment(456, "Flush this before shutdown".into())?;
    client.close();
    worker(
        &db,
        commands,
        &output,
        client.latest.clone(),
        0,
        Some(directory.path().into()),
    )?;
    let events = client.poll();
    assert_eq!(
        events
            .iter()
            .filter(
                |e| matches!(e,Event::ServiceError(message) if message=="Microphone disconnected")
            )
            .count(),
        2
    );
    assert!(client.closed());
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(method, _)| method == "sensor.stop")
            .count(),
        2
    );
    assert!(calls.iter().any(|(method, _)| method == "sensor.configure"));
    assert_eq!(calls.last().unwrap().0, "host.shutdown");
    let published = published.lock().unwrap();
    assert_eq!(published.len(), 1);
    let event: Durable = serde_json::from_value(published[0].clone())?;
    assert!(
        matches!(event,Durable::Comment{time:456,body,..} if body=="Flush this before shutdown")
    );
    assert!(store.utterances()?.is_empty());
    Ok(())
}

#[test]
fn worker_projects_committed_events_ignores_deletions_and_stops_when_gui_disconnects() -> Result<()>
{
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("db.sqlite");
    let store = crate::Store::open(&db)?;
    let now = chrono::Utc::now();
    let segment = crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: now,
        end: now + chrono::Duration::seconds(1),
        text: "Committed text".into(),
    };
    let message = store.ingest_segment(&segment)?.unwrap();
    store.ingest_activity(crate::activity::ActivityPayload {
        event_id: "navigation-1".into(),
        time: now.timestamp_millis(),
        application: "Chrome".into(),
        action: "navigation".into(),
        url: Some("https://example.test/".into()),
        ..Default::default()
    })?;
    let _control = Endpoint::serve(&directory.path().join("control.sock"), |method, _| {
        Ok(if method == "sensors.list" {
            json!({"status":{"audio":{"phase":"running","pid":null,"error":null,"generation":1}}})
        } else {
            json!(true)
        })
    })?;
    let (mut client, commands, output) = Client::channels();
    let disconnect = Arc::new(Mutex::new(Some(client.commands.clone())));
    let mut original = Some(client.commands);
    client.commands = mpsc::channel().0;
    drop(original.take());
    let state = disconnect.clone();
    let _storage = Endpoint::serve(&directory.path().join("storage.sock"), move |method, _| {
        Ok(match method {
            "live.snapshot" => {
                json!({"audio":AudioLive{phase:Phase::Running,input:0.4,active:true,..Default::default()}})
            }
            "events.subscribe" => {
                state.lock().unwrap().take();
                json!(Page {
                    cursor: 8,
                    changes: vec![
                        protocol::Change {
                            seq: 1,
                            kind: "transcript".into(),
                            key: format!("message:{}", message.id),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 2,
                            kind: "transcript".into(),
                            key: "message:missing".into(),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 3,
                            kind: "transcript".into(),
                            key: "message:999999".into(),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 4,
                            kind: "activity".into(),
                            key: "activity:navigation-1".into(),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 5,
                            kind: "activity".into(),
                            key: "unknown:1".into(),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 6,
                            kind: "comment".into(),
                            key: "note:1".into(),
                            operation: "insert".into(),
                            time: 0
                        },
                        protocol::Change {
                            seq: 7,
                            kind: "activity".into(),
                            key: "activity:deleted".into(),
                            operation: "delete".into(),
                            time: 0
                        },
                    ]
                })
            }
            _ => json!(true),
        })
    })?;
    worker(
        &db,
        commands,
        &output,
        client.latest.clone(),
        0,
        Some(directory.path().into()),
    )?;
    let events = client.poll();
    assert!(events.iter().any(|e|matches!(e,Event::Transcript(actual) if actual.id==segment.id&&actual.text==segment.text)));
    assert!(events.iter().any(|e| matches!(e, Event::Ready)));
    let activity = client.poll_activity();
    assert_eq!(activity.len(), 1);
    assert_eq!(
        activity[0].event.url.as_deref(),
        Some("https://example.test/")
    );
    assert!(client.take_changed());
    assert!(client.audio_active());
    Ok(())
}

#[test]
fn public_adapter_reports_startup_and_malformed_host_state_errors() -> Result<()> {
    for missing_database in [true, false] {
        let directory = tempfile::tempdir()?;
        let db = directory.path().join("db.sqlite");
        if !missing_database {
            crate::Store::open(&db)?;
        }
        let _control = Endpoint::serve(&directory.path().join("control.sock"), |method, _| {
            Ok(if method == "sensors.list" {
                json!({"status":"invalid host status"})
            } else {
                json!(true)
            })
        })?;
        let _storage = Endpoint::serve(&directory.path().join("storage.sock"), |_, _| {
            Ok(json!(true))
        })?;
        let mut client = Client::at(&db, directory.path().into());
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let error = loop {
            if let Some(error) = client.poll().into_iter().find_map(|e| {
                if let Event::ServiceError(error) = e {
                    Some(error)
                } else {
                    None
                }
            }) {
                break error;
            }
            anyhow::ensure!(
                std::time::Instant::now() < until,
                "Worker did not report a fatal startup error"
            );
            thread::sleep(Duration::from_millis(1));
        };
        assert!(error.starts_with("Worklog service:"));
        if missing_database {
            assert!(!db.exists());
        } else {
            assert!(error.contains("invalid type"), "{error}");
        }
    }
    Ok(())
}

#[test]
fn default_adapter_reports_missing_home_without_launching_a_service() -> Result<()> {
    const CHILD: &str = "WORKLOG_CLIENT_WITHOUT_HOME";
    if std::env::var_os(CHILD).is_some() {
        let directory = tempfile::tempdir()?;
        let mut client = Client::new(&directory.path().join("db.sqlite"));
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(error) = client.poll().into_iter().find_map(|e| {
                if let Event::ServiceError(error) = e {
                    Some(error)
                } else {
                    None
                }
            }) {
                assert!(error.contains("HOME missing"), "{error}");
                break;
            }
            anyhow::ensure!(
                std::time::Instant::now() < until,
                "Missing HOME was not reported"
            );
            thread::sleep(Duration::from_millis(1));
        }
        return Ok(());
    }
    let test = format!(
        "{}::default_adapter_reports_missing_home_without_launching_a_service",
        module_path!().split_once("::").unwrap().1
    );
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", &test, "--nocapture"])
        .env(CHILD, "1")
        .env_remove("HOME")
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn rejected_comment_delivery_remains_durable_and_prevents_a_false_close_acknowledgement()
-> Result<()> {
    for closing in [false, true] {
        let directory = tempfile::tempdir()?;
        let db = directory.path().join("db.sqlite");
        crate::Store::open(&db)?;
        let shutdowns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = shutdowns.clone();
        let _control =
            Endpoint::serve(&directory.path().join("control.sock"), move |method, _| {
                if method == "host.shutdown" {
                    observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(if method == "sensors.list" {
                    json!({"status":{}})
                } else {
                    json!(true)
                })
            })?;
        let (mut client, commands, output) = Client::channels();
        client.comment(777, "Keep this pending".into())?;
        if closing {
            client.close();
        }
        let disconnect = Arc::new(Mutex::new(Some(client.commands.clone())));
        client.commands = mpsc::channel().0;
        let _storage =
            Endpoint::serve(&directory.path().join("storage.sock"), move |method, _| {
                if method == "events.publish" {
                    anyhow::bail!("Storage temporarily offline");
                }
                Ok(if method == "events.subscribe" {
                    disconnect.lock().unwrap().take();
                    json!(Page {
                        cursor: 0,
                        changes: vec![]
                    })
                } else {
                    json!(true)
                })
            })?;
        let result = worker(
            &db,
            commands,
            &output,
            client.latest.clone(),
            0,
            Some(directory.path().into()),
        );
        if closing {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Storage temporarily offline")
            );
        } else {
            result?;
        }
        client.poll();
        assert!(!client.closed());
        assert_eq!(shutdowns.load(std::sync::atomic::Ordering::Relaxed), 0);
        let pending = Outbox::new(
            super::super::outbox_dir(&db).join("comments"),
            directory.path().join("storage.sock"),
        )?;
        assert!(pending.pending(), "Unacknowledged comment was discarded");
    }
    Ok(())
}

#[test]
fn a_failed_status_poll_requests_host_recovery_without_losing_committed_changes() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let db = directory.path().join("db.sqlite");
    crate::Store::open(&db)?;
    let _control = Endpoint::serve(&directory.path().join("control.sock"), |method, _| {
        if method == "sensors.list" {
            anyhow::bail!("Host restarting");
        }
        Ok(json!(true))
    })?;
    let (mut client, commands, output) = Client::channels();
    let disconnect = Arc::new(Mutex::new(Some(client.commands.clone())));
    client.commands = mpsc::channel().0;
    let _storage = Endpoint::serve(&directory.path().join("storage.sock"), move |method, _| {
        Ok(match method {
            "events.subscribe" => {
                disconnect.lock().unwrap().take();
                json!(Page {
                    cursor: 1,
                    changes: vec![protocol::Change {
                        seq: 1,
                        kind: "comment".into(),
                        key: "note:1".into(),
                        operation: "insert".into(),
                        time: 0
                    }]
                })
            }
            "live.snapshot" => json!({"audio":{"malformed":"wait for the next snapshot"}}),
            _ => json!(true),
        })
    })?;
    let launches = std::cell::Cell::new(0);
    worker_with(
        &db,
        commands,
        &output,
        client.latest.clone(),
        0,
        Some(directory.path().into()),
        &crate::time_source::SystemTime,
        |_| {
            launches.set(launches.get() + 1);
            anyhow::bail!("Still starting")
        },
    )?;
    assert_eq!(launches.get(), 1);
    assert!(client.poll().is_empty());
    assert!(client.take_changed());
    assert!(!client.audio_active());
    Ok(())
}

#[test]
fn direct_sensor_controls_cover_all_four_modes_without_restarting_active_sensors() -> Result<()> {
    for initial in [[false, false], [true, false], [false, true], [true, true]] {
        for target in [[false, false], [true, false], [false, true], [true, true]] {
            let (mut client, commands, _updates) = Client::channels();
            for (index, sensor) in [SensorId::Audio, SensorId::Activity]
                .into_iter()
                .enumerate()
            {
                client.statuses.insert(
                    sensor,
                    Status {
                        phase: if initial[index] {
                            Phase::Running
                        } else {
                            Phase::Stopped
                        },
                        pid: initial[index].then_some(100 + index as u32),
                        error: None,
                        generation: 7,
                    },
                );
            }
            let original = client.statuses.clone();
            let settings = AudioSettings {
                retain_audio: true,
                transcribe: true,
                input: "Chosen microphone".into(),
                ..Default::default()
            };
            for (index, sensor) in [SensorId::Audio, SensorId::Activity]
                .into_iter()
                .enumerate()
            {
                client.set_active(sensor, target[index], &settings)?;
            }
            assert_eq!(client.selected, target);
            let sent: Vec<_> = commands.try_iter().collect();
            assert_eq!(
                sent.len(),
                initial
                    .iter()
                    .zip(target)
                    .filter(|(a, b)| **a != *b)
                    .count()
            );
            for envelope in &sent {
                match &envelope.command {
                    Command::Start(sensor, config) => {
                        let index = usize::from(*sensor == SensorId::Activity);
                        assert!(!initial[index] && target[index]);
                        assert_eq!(config.input, settings.input);
                    }
                    Command::Stop(sensor) => {
                        let index = usize::from(*sensor == SensorId::Activity);
                        assert!(initial[index] && !target[index]);
                    }
                    _ => panic!("Mode change sent an unrelated command"),
                }
            }
            for (index, sensor) in [SensorId::Audio, SensorId::Activity]
                .into_iter()
                .enumerate()
            {
                if initial[index] == target[index] {
                    assert_eq!(client.statuses[&sensor], original[&sensor]);
                } else {
                    assert_eq!(
                        client.statuses[&sensor].phase,
                        if target[index] {
                            Phase::Starting
                        } else {
                            Phase::Stopping
                        }
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn direct_sensor_retry_and_failed_delivery_do_not_claim_false_running_state() -> Result<()> {
    let (mut client, commands, _updates) = Client::channels();
    client.statuses.insert(
        SensorId::Audio,
        Status {
            phase: Phase::Failed,
            error: Some("Failed device".into()),
            ..Default::default()
        },
    );
    client.set_active(SensorId::Audio, true, &AudioSettings::default())?;
    assert!(matches!(
        commands.try_recv()?.command,
        Command::Start(SensorId::Audio, _)
    ));
    assert_eq!(client.statuses[&SensorId::Audio].phase, Phase::Starting);
    client.set_active(SensorId::Audio, false, &AudioSettings::default())?;
    assert!(matches!(
        commands.try_recv()?.command,
        Command::Stop(SensorId::Audio)
    ));
    assert_eq!(client.statuses[&SensorId::Audio].phase, Phase::Stopping);
    client.set_active(SensorId::Audio, false, &AudioSettings::default())?;
    assert!(commands.try_iter().next().is_none());
    drop(commands);
    client.selected[1] = false;
    let before = client.statuses.clone();
    assert!(
        client
            .set_active(SensorId::Activity, true, &AudioSettings::default())
            .is_err()
    );
    assert_eq!(client.statuses, before);
    assert!(!client.selected[1]);
    Ok(())
}
