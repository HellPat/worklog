use super::*;
use anyhow::{Context as _, ensure};
use std::{
    process::{Child, Command, Stdio},
    time::Instant,
};

const CASE: &str = "WORKLOG_SENSOR_DELIVERY_CASE";
const DIRECTORY: &str = "WORKLOG_SENSOR_DELIVERY_DIRECTORY";

struct CannedSensor {
    directory: std::path::PathBuf,
    finished_checks: std::cell::Cell<usize>,
    events: Vec<Durable>,
    stopped: bool,
}
impl Sensor for CannedSensor {
    fn poll(&mut self) -> Result<Vec<Durable>> {
        Ok(std::mem::take(&mut self.events))
    }
    fn stop(&mut self) {
        self.stopped = true;
    }
    fn configure(&mut self, config: Value) -> Result<()> {
        self.events.push(Durable::Comment {
            id: "final-comment".into(),
            time: 3000,
            body: config["body"]
                .as_str()
                .context("Missing final comment")?
                .into(),
        });
        Ok(())
    }
    fn finished(&self) -> bool {
        if self.stopped {
            let count = self.finished_checks.get() + 1;
            self.finished_checks.set(count);
            let _ = std::fs::write(self.directory.join("finished-checks"), count.to_string());
        }
        self.stopped
    }
    fn status(&self) -> Status {
        Status {
            phase: if self.stopped {
                Phase::Stopping
            } else {
                Phase::Running
            },
            pid: Some(std::process::id()),
            ..Default::default()
        }
    }
    fn live(&self) -> Value {
        json!({"phase":"running","drafts":["uncommitted words"],"levels":[0.5,0.5,0.5,0.5,0.5]})
    }
}
fn canned_runtime(sensor: SensorId, config: &Value, db: &Path) -> Result<Box<dyn Sensor>> {
    ensure!(
        sensor == SensorId::Audio && config == &json!({}),
        "Unexpected sensor configuration"
    );
    let directory = db.parent().context("Missing sensor directory")?.to_owned();
    std::fs::write(directory.join("factory-waiting"), b"initializing")?;
    wait_for(|| {
        ensure!(
            directory.join("allow-factory").exists(),
            "Factory has not been released"
        );
        Ok(())
    })?;
    Ok(Box::new(CannedSensor {
        directory,
        finished_checks: std::cell::Cell::new(0),
        stopped: false,
        events: vec![
            Durable::Comment {
                id: "first-comment".into(),
                time: 1000,
                body: "First note".into(),
            },
            Durable::Utterance(crate::model::Segment {
                id: uuid::Uuid::from_u128(42),
                source: "microphone".into(),
                start: chrono::DateTime::from_timestamp_millis(1000).context("Invalid start")?,
                end: chrono::DateTime::from_timestamp_millis(2000).context("Invalid end")?,
                text: "  Canned speech  ".into(),
            }),
            Durable::Activity(crate::activity::ActivityPayload {
                event_id: "sensor-activity".into(),
                time: 1500,
                application: "Browser".into(),
                action: "navigation".into(),
                url: Some("https://example.test/full-context".into()),
                metadata: json!({"children":[{"value":"Full original context"}]}),
                ..Default::default()
            }),
        ],
    }))
}

#[derive(Default)]
struct Processes(Vec<Child>);
impl Drop for Processes {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn exact(name: &str) -> Result<String> {
    Ok(format!(
        "{}::{name}",
        module_path!()
            .split_once("::")
            .context("Missing test module")?
            .1
    ))
}
fn launch(dir: &Path, test: &str, case: &str) -> Result<Child> {
    Ok(Command::new(std::env::current_exe()?)
        .args(["--exact", test, "--nocapture"])
        .env(CASE, case)
        .env(DIRECTORY, dir)
        .env_remove("WORKLOG_SENSOR_TEST")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(dir.join(format!("{case}.log")))?)
        .spawn()?)
}
fn wait_for(mut check: impl FnMut() -> Result<()>) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match check() {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() >= until => return Err(error),
            _ => thread::sleep(Duration::from_millis(5)),
        }
    }
}

#[test]
fn durable_sensor_events_cross_the_real_outbox_and_storage_before_stop_finishes() -> Result<()> {
    if let Ok(case) = std::env::var(CASE) {
        let dir = std::path::PathBuf::from(
            std::env::var_os(DIRECTORY).context("Missing private directory")?,
        );
        let db = dir.join("sensor.sqlite");
        return match case.as_str() {
            "storage" => crate::host::storage::run(&db, &dir),
            "sensor" => run_with_factory(SensorId::Audio, &db, &dir, canned_runtime),
            _ => anyhow::bail!("Unknown private sensor case"),
        };
    }
    let directory = tempfile::Builder::new()
        .prefix("wlk-delivery-")
        .tempdir_in("/private/tmp")?;
    let dir = directory.path();
    let db = dir.join("sensor.sqlite");
    let endpoint = dir.join("storage.sock");
    let test =
        exact("durable_sensor_events_cross_the_real_outbox_and_storage_before_stop_finishes")?;
    let mut processes = Processes::default();
    processes.0.push(launch(dir, &test, "storage")?);
    wait_for(|| {
        protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":1})).map(|_| ())
    })?;
    processes.0.push(launch(dir, &test, "sensor")?);
    let sensor = dir.join("audio.sock");
    wait_for(|| {
        ensure!(
            dir.join("factory-waiting").exists(),
            "Factory has not started"
        );
        Ok(())
    })?;
    let initialized: Value = protocol::call(&sensor, "initialize", json!({"protocol":1}))?;
    assert_eq!(initialized["protocol"], 1);
    assert_eq!(
        initialized["pid"].as_u64(),
        Some(u64::from(processes.0[1].id()))
    );
    let starting: Status = protocol::call(&sensor, "sensor.status", json!({}))?;
    assert_eq!(starting.phase, Phase::Starting);
    assert_eq!(starting.pid, Some(processes.0[1].id()));
    let discovery: Value = protocol::call(&sensor, "rpc.discover", json!({}))?;
    assert!(
        discovery["methods"]
            .as_array()
            .context("Missing discovery methods")?
            .iter()
            .any(|method| method["name"] == "sensor.stop")
    );
    std::fs::write(dir.join("allow-factory"), b"ready")?;
    wait_for(|| {
        let status: Status = protocol::call(&sensor, "sensor.status", json!({}))?;
        ensure!(status.phase == Phase::Running, "Sensor has not started");
        Ok(())
    })?;
    wait_for(|| {
        let store = crate::Store::open_view(&db)?;
        ensure!(
            store.utterances()?.len() == 1 && store.timeline_entries()?.len() == 1,
            "Durable events have not committed"
        );
        let day = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).context("Invalid day")?;
        ensure!(
            store.activity_for_day(day)?.len() == 1,
            "Activity has not committed"
        );
        Ok(())
    })?;
    // Hold the writer so Stop must wait for the last durable event's acknowledgement.
    let blocker = rusqlite::Connection::open(&db)?;
    blocker.execute_batch("BEGIN IMMEDIATE")?;
    let _: Value = protocol::call(
        &sensor,
        "sensor.configure",
        json!({"body":"Final note before stopping"}),
    )?;
    let _: Value = protocol::call(&sensor, "sensor.stop", json!({}))?;
    wait_for(|| {
        let count: usize = std::fs::read_to_string(dir.join("finished-checks"))?.parse()?;
        ensure!(
            count >= 2,
            "Sensor did not wait for its pending durable write"
        );
        ensure!(
            processes.0[1].try_wait()?.is_none(),
            "Sensor exited before storage could commit"
        );
        Ok(())
    })?;
    blocker.execute_batch("COMMIT")?;
    wait_for(|| {
        let exit = processes.0[1]
            .try_wait()?
            .context("Sensor is still draining")?;
        ensure!(
            exit.success(),
            "Canned sensor failed: {}",
            std::fs::read_to_string(dir.join("sensor.log"))?
        );
        Ok(())
    })?;
    let store = crate::Store::open_view(&db)?;
    let utterances = store.utterances()?;
    assert_eq!(utterances.len(), 1);
    assert_eq!(utterances[0].text, "Canned speech");
    assert_eq!(utterances[0].speaker, "Me");
    assert_eq!(
        store.segment_for_message(utterances[0].id)?.id,
        uuid::Uuid::from_u128(42)
    );
    let comments = store.timeline_entries()?;
    assert_eq!(
        comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(),
        ["First note", "Final note before stopping"]
    );
    let day = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).context("Invalid day")?;
    let activity = store.activity_for_day(day)?;
    assert_eq!(activity.len(), 1);
    assert_eq!(
        activity[0].event.metadata["children"][0]["value"],
        "Full original context"
    );
    assert!(
        !Outbox::new(
            super::super::outbox_dir(&db).join("audio"),
            endpoint.clone()
        )?
        .pending()
    );
    let live: Value = protocol::call(&endpoint, "live.snapshot", json!({}))?;
    assert_eq!(live["audio"]["phase"], "stopped");
    assert_eq!(live["audio"]["drafts"], json!([]));
    assert_eq!(live["audio"]["levels"], json!([0, 0, 0, 0, 0]));
    let _: Value = protocol::call(&endpoint, "host.shutdown", json!({}))?;
    wait_for(|| {
        ensure!(
            processes.0[0].try_wait()?.is_some_and(|s| s.success()),
            "Storage did not finish"
        );
        Ok(())
    })?;
    Ok(())
}

#[test]
fn the_native_audio_factory_rejects_invalid_models_before_capture_can_start() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let error = runtime(
        SensorId::Audio,
        &json!({"model":"missing-engine"}),
        &directory.path().join("unused.sqlite"),
    )
    .err()
    .context("Invalid model started a sensor")?;
    assert!(error.to_string().contains("unknown variant"), "{error:#}");
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    Ok(())
}

#[test]
fn failed_sensor_startup_preserves_the_cause_and_existing_files_without_opening_a_database()
-> Result<()> {
    fn unavailable(_: SensorId, _: &Value, _: &Path) -> Result<Box<dyn Sensor>> {
        anyhow::bail!("Canned sensor plugin initialization failed")
    }
    if let Ok(case) = std::env::var(CASE) {
        let dir = std::path::PathBuf::from(
            std::env::var_os(DIRECTORY).context("Missing private directory")?,
        );
        let db = dir.join("unused.sqlite");
        let blocked = super::super::outbox_dir(&db);
        if case == "outbox-blocked" {
            std::fs::write(&blocked, b"Important existing file")?;
        }
        let error = run_with_factory(SensorId::Audio, &db, &dir, unavailable)
            .err()
            .context("Sensor startup failure was ignored")?;
        if case == "outbox-blocked" {
            assert!(
                error.is::<std::io::Error>(),
                "Factory was called before outbox validation: {error:#}"
            );
            assert_eq!(std::fs::read(&blocked)?, b"Important existing file");
        } else {
            assert_eq!(
                error.to_string(),
                "Canned sensor plugin initialization failed"
            );
        }
        assert!(!db.exists());
        return Ok(());
    }
    let test = exact(
        "failed_sensor_startup_preserves_the_cause_and_existing_files_without_opening_a_database",
    )?;
    for case in ["factory-failure", "outbox-blocked"] {
        let directory = tempfile::Builder::new()
            .prefix("wlk-factory-")
            .tempdir_in("/private/tmp")?;
        let mut children = Processes(vec![launch(directory.path(), &test, case)?]);
        wait_for(|| {
            let exit = children.0[0]
                .try_wait()?
                .context("Startup has not returned")?;
            ensure!(
                exit.success(),
                "Sensor startup failure contract failed: {}",
                std::fs::read_to_string(directory.path().join(format!("{case}.log")))?
            );
            Ok(())
        })?;
        assert!(!directory.path().join("unused.sqlite").exists());
    }
    Ok(())
}

#[test]
fn durable_publication_only_backs_off_when_idle_or_storage_rejects_the_attempt() {
    assert_eq!(
        publication_pause(Ok(true)),
        None,
        "Queued committed events must drain without idle delays"
    );
    assert_eq!(
        publication_pause(Ok(false)),
        Some(Duration::from_millis(100))
    );
    assert_eq!(
        publication_pause(Err(anyhow::anyhow!("Storage unavailable"))),
        Some(Duration::from_millis(100))
    );
}

#[test]
fn publisher_cleanup_waits_for_all_inflight_jobs_on_success_and_failure() -> Result<()> {
    for fail in [false, true] {
        let running = Arc::new(AtomicBool::new(true));
        let mut workers = vec![];
        let mut releases = vec![];
        let (finished, completions) = mpsc::channel();
        for index in 0..2 {
            let (release, gate) = mpsc::channel();
            releases.push(release);
            let running = running.clone();
            let finished = finished.clone();
            workers.push(thread::spawn(move || {
                gate.recv_timeout(Duration::from_secs(5))
                    .expect("Publisher was not released");
                assert!(
                    !running.load(Ordering::Acquire),
                    "Publisher stopped before cancellation"
                );
                finished.send(index).unwrap();
            }));
        }
        let publishers = Publishers {
            running: running.clone(),
            workers,
        };
        let (completed, result) = mpsc::channel();
        let finisher = thread::spawn(move || {
            let outcome = (|| -> Result<()> {
                let _publishers = publishers;
                if fail {
                    anyhow::bail!("Canned sensor polling failure");
                }
                Ok(())
            })();
            completed.send(outcome).unwrap();
        });
        wait_for(|| {
            ensure!(
                !running.load(Ordering::Acquire),
                "Publishers were not cancelled"
            );
            Ok(())
        })?;
        assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
        releases[0].send(())?;
        assert_eq!(completions.recv_timeout(Duration::from_secs(2))?, 0);
        assert!(
            matches!(
                result.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "Sensor returned while its second publisher was still in flight"
        );
        releases[1].send(())?;
        assert_eq!(completions.recv_timeout(Duration::from_secs(2))?, 1);
        let outcome = result.recv_timeout(Duration::from_secs(2))?;
        assert_eq!(outcome.is_err(), fail);
        if let Err(error) = outcome {
            assert_eq!(error.to_string(), "Canned sensor polling failure");
        }
        finisher.join().expect("Publisher cleanup thread panicked");
    }
    Ok(())
}
