//! Real subprocess/Unix-socket tests, without windows, permission prompts or devices.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use team_up_gpui_spike::{
    Store,
    audio_settings::AudioSettings,
    host::{
        protocol::{self, Durable, Phase, SensorId, Start, Status},
        storage::Outbox,
    },
};
const BIN: &str = env!("CARGO_BIN_EXE_team-up-gpui-spike");

#[path = "canned_endpoint.rs"]
mod canned_endpoint;

pub fn native_activity_startup_failure_exits_with_a_diagnosis_without_capture() -> Result<()> {
    let mut h = Harness::new()?;
    h.storage = Some(h.spawn("storage")?);
    wait(|| protocol::call::<Value>(&h.path("storage.sock"), "initialize", json!({"protocol":1})))?;
    let log = h.path("native-activity-error.log");
    let mut child = Command::new(BIN)
        .args(["--worklog-process", "activity"])
        .arg(&h.db)
        .arg(h.dir.path())
        .env_remove("HOME")
        .env_remove("WORKLOG_SENSOR_TEST")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log)?)
        .spawn()?;
    let result = (|| -> Result<()> {
        wait(|| {
            let exit = child
                .try_wait()?
                .context("Native activity startup has not exited")?;
            ensure!(
                !exit.success(),
                "Missing HOME was accepted by native activity"
            );
            Ok(())
        })?;
        let details = std::fs::read_to_string(log)?;
        ensure!(
            details.contains("Activity collector stopped")
                && details.contains("HOME is unavailable"),
            "Missing native root cause: {details}"
        );
        let store = Store::open_view(&h.db)?;
        ensure!(
            store
                .activity_for_day(chrono::Utc::now().date_naive())?
                .is_empty(),
            "Failed startup recorded activity"
        );
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub fn supervision_replaces_an_unresponsive_sensor_without_interrupting_its_peer() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    let activity = h.start(SensorId::Activity)?;
    let pid = audio.pid.context("Missing audio PID")?;
    // Resume on failure so Harness can always shut the test's processes down.
    struct Resume(Option<u32>);
    impl Drop for Resume {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                let _ = Command::new("/bin/kill")
                    .args(["-CONT", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
    let mut resume = Resume(Some(pid));
    ensure!(
        Command::new("/bin/kill")
            .args(["-STOP", &pid.to_string()])
            .status()?
            .success(),
        "Cannot pause the test sensor"
    );
    // The production watchdog is 10s, with 3s RPC deadlines and restart backoff.
    wait_for(Duration::from_secs(25), || {
        let states = h.statuses()?;
        let current = &states[&SensorId::Audio];
        ensure!(
            current.phase == Phase::Running && current.pid.is_some() && current.pid != Some(pid),
            "Heartbeat watchdog has not replaced the stopped process"
        );
        ensure!(
            current.generation > audio.generation,
            "Watchdog recovery did not advance generation"
        );
        ensure!(
            states[&SensorId::Activity].pid == activity.pid
                && states[&SensorId::Activity].phase == Phase::Running,
            "Audio watchdog interrupted activity"
        );
        Ok(())
    })?;
    resume.0 = None;
    h.stop(SensorId::Audio)?;
    h.stop(SensorId::Activity)?;
    Ok(())
}

pub fn supervision_recovers_from_unwritable_configuration_without_losing_settings() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    // A directory occupying the config filename deterministically rejects the
    // write, even when tests run as a user with broad filesystem permissions.
    let config_path = h.path("audio-config.json");
    std::fs::create_dir(&config_path)?;
    let _: Value = protocol::call(
        &h.path("control.sock"),
        "sensor.start",
        Start {
            sensor: SensorId::Audio,
            config: json!({"input":"Old microphone"}),
        },
    )?;
    wait(|| {
        let states = h.statuses()?;
        let audio = &states[&SensorId::Audio];
        ensure!(
            audio.phase == Phase::Failed,
            "Awaiting config-write failure"
        );
        ensure!(audio.pid.is_none(), "A process started without its config");
        ensure!(
            audio
                .error
                .as_deref()
                .is_some_and(|error| !error.is_empty()),
            "Failure has no diagnosis"
        );
        ensure!(
            states[&SensorId::Activity].phase == Phase::Stopped,
            "Unselected sensor started"
        );
        Ok(())
    })?;
    let settings = json!({"input":"Replacement microphone","output":"Replacement output"});
    let _: Value = protocol::call(
        &h.path("control.sock"),
        "sensor.configure",
        Start {
            sensor: SensorId::Audio,
            config: settings.clone(),
        },
    )?;
    std::fs::remove_dir(&config_path)?;
    wait(|| {
        let states = h.statuses()?;
        let audio = &states[&SensorId::Audio];
        ensure!(
            audio.phase == Phase::Running,
            "Sensor did not recover from config failure"
        );
        ensure!(
            audio.generation >= 2 && audio.pid.is_some(),
            "Missing replacement generation"
        );
        ensure!(
            audio.error.is_none(),
            "Stale startup error survived recovery"
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(&config_path)?)?;
        ensure!(saved == settings, "Recovery discarded the latest settings");
        Ok(())
    })?;
    h.stop(SensorId::Audio)?;
    // Stop is idempotent, including sensors that have never had a process.
    h.stop(SensorId::Audio)?;
    h.stop(SensorId::Activity)?;
    Ok(())
}

pub fn supervision_adopts_late_sensors_configures_them_and_recovers_their_crash() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let activity = h.start(SensorId::Activity)?;
    {
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let phase = Arc::new(Mutex::new(Phase::Stopped));
        let reads = Arc::new(AtomicUsize::new(0));
        let reported = phase.clone();
        let observed = reads.clone();
        let _inactive =
            canned_endpoint::Endpoint::serve(&h.path("audio.sock"), move |method, _| {
                ensure!(
                    method == "sensor.status",
                    "An inactive endpoint was controlled: {method}"
                );
                let count = observed.fetch_add(1, Ordering::SeqCst);
                Ok(json!(Status {
                    phase: *reported.lock().unwrap(),
                    // The first discovery may race the supervisor's initial probe.
                    // Publish identity only after that probe, while still inactive.
                    pid: (count > 0).then(std::process::id),
                    ..Default::default()
                }))
            })?;
        for inactive in [Phase::Stopped, Phase::Stopping] {
            *phase.lock().unwrap() = inactive;
            let before = reads.load(Ordering::SeqCst);
            wait(|| {
                ensure!(
                    reads.load(Ordering::SeqCst) >= before + 4,
                    "Inactive endpoint has not been observed"
                );
                Ok(())
            })?;
            let states = h.statuses()?;
            ensure!(
                states[&SensorId::Audio] == Status::default(),
                "Inactive sensor was adopted"
            );
            ensure!(
                states[&SensorId::Activity].pid == activity.pid,
                "Inactive discovery restarted the other sensor"
            );
        }
    }
    let standalone_dir = h.path("standalone-audio");
    std::fs::create_dir_all(&standalone_dir)?;
    let mut standalone = h.spawn_in("audio", &standalone_dir)?;
    let pid = standalone.id();
    let unavailable = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let failures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fail_status = unavailable.clone();
    let observed_failures = failures.clone();
    let actual = standalone_dir.join("audio.sock");
    let mut proxy = None;
    let result = (|| -> Result<()> {
        proxy = Some(canned_endpoint::Endpoint::serve(
            &h.path("audio.sock"),
            move |method, params| {
                if method == "sensor.status"
                    && fail_status.load(std::sync::atomic::Ordering::SeqCst)
                {
                    observed_failures.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    anyhow::bail!("Canned temporary sensor status failure");
                }
                protocol::call::<Value>(&actual, method, params)
            },
        )?);
        wait(|| {
            let states = h.statuses()?;
            let audio = &states[&SensorId::Audio];
            ensure!(
                audio.phase == Phase::Running && audio.pid == Some(pid),
                "Late sensor was not adopted"
            );
            ensure!(audio.generation == 0, "Adoption respawned the sensor");
            Ok(())
        })?;
        let _: Value = protocol::call(
            &h.path("control.sock"),
            "sensor.configure",
            Start {
                sensor: SensorId::Audio,
                config: json!({"fixture_live":protocol::AudioLive {
                    phase: Phase::Running,
                    input: 0.42,
                    active: true,
                    ..Default::default()
                }}),
            },
        )?;
        wait(|| {
            let live: Value = protocol::call(&h.path("storage.sock"), "live.snapshot", json!({}))?;
            ensure!(
                live["audio"]["input"]
                    .as_f64()
                    .is_some_and(|n| (n - 0.42).abs() < 0.001),
                "Configuration did not reach adopted sensor"
            );
            Ok(())
        })?;
        let before_failure = h.statuses()?[&SensorId::Audio].clone();
        unavailable.store(true, std::sync::atomic::Ordering::SeqCst);
        wait(|| {
            ensure!(
                failures.load(std::sync::atomic::Ordering::SeqCst) >= 3,
                "Transient status failures have not been observed"
            );
            Ok(())
        })?;
        ensure!(
            h.statuses()?[&SensorId::Audio] == before_failure,
            "A connectable sensor was replaced after a transient status error"
        );
        ensure!(
            h.statuses()?[&SensorId::Activity].pid == activity.pid,
            "A transient audio status error restarted activity"
        );
        unavailable.store(false, std::sync::atomic::Ordering::SeqCst);
        let status: Status = protocol::call(&h.path("audio.sock"), "sensor.status", json!({}))?;
        ensure!(
            status.pid == Some(pid),
            "Status recovery lost the original process"
        );
        standalone.kill()?;
        standalone.wait()?;
        drop(proxy.take());
        wait(|| {
            let states = h.statuses()?;
            let audio = &states[&SensorId::Audio];
            ensure!(
                audio.phase == Phase::Running && audio.pid.is_some() && audio.pid != Some(pid),
                "Adopted sensor was not recovered after exit"
            );
            ensure!(
                audio.generation >= 1,
                "Recovery did not advance the generation"
            );
            ensure!(
                states[&SensorId::Activity].pid == activity.pid,
                "Audio recovery restarted activity"
            );
            Ok(())
        })?;
        h.stop(SensorId::Audio)?;
        h.stop(SensorId::Activity)?;
        Ok(())
    })();
    let _ = standalone.kill();
    let _ = standalone.wait();
    drop(proxy);
    result
}

pub fn supervision_reuses_independent_storage_and_shutdown_waits_for_it() -> Result<()> {
    let mut h = Harness::new()?;
    h.storage = Some(h.spawn("storage")?);
    let storage_pid = h.storage.as_ref().context("Missing storage child")?.id();
    wait(|| protocol::call::<Value>(&h.path("storage.sock"), "initialize", json!({"protocol":1})))?;
    h.launch()?;
    let init: Value = protocol::call(&h.path("storage.sock"), "initialize", json!({"protocol":1}))?;
    ensure!(init["pid"] == storage_pid, "Host replaced existing storage");
    let _: Value = protocol::call(&h.path("control.sock"), "host.shutdown", json!({}))?;
    wait(|| {
        ensure!(
            h.host
                .as_mut()
                .context("Missing host")?
                .try_wait()?
                .is_some_and(|s| s.success()),
            "Host did not finish closing"
        );
        ensure!(
            h.storage
                .as_mut()
                .context("Missing storage")?
                .try_wait()?
                .is_some_and(|s| s.success()),
            "Independent storage did not stop"
        );
        Ok(())
    })?;
    Ok(())
}
pub fn bootstrap_and_unknown_rpc_requests_preserve_running_services() -> Result<()> {
    for from_fixture in [false, true] {
        let mut h = Harness::new()?;
        h.launch()?;
        let fixture = h.path("transcript.json");
        std::fs::write(
            &fixture,
            serde_json::to_vec(&json!([{"time":1000,"text":"Imported fixture words"}]))?,
        )?;
        let params = if from_fixture {
            json!({"fixture":fixture})
        } else {
            json!({})
        };
        let result: Value = protocol::call(&h.path("storage.sock"), "storage.bootstrap", params)?;
        ensure!(result == json!(true), "Bootstrap was not acknowledged");
        let messages = Store::open_view(&h.db)?.utterances()?;
        ensure!(
            !messages.is_empty(),
            "Bootstrap did not load its transcript"
        );
        if from_fixture {
            ensure!(
                messages.len() == 1 && messages[0].text == "Imported fixture words",
                "Wrong imported transcript"
            );
        }
        ensure!(
            protocol::call::<Value>(
                &h.path("storage.sock"),
                "storage.bootstrap",
                json!({"fixture":h.path("missing.json")})
            )
            .is_err(),
            "Missing fixture accepted"
        );
        ensure!(
            Store::open_view(&h.db)?.utterances()?.len() == messages.len(),
            "Failed bootstrap changed data"
        );
        ensure!(
            protocol::call::<Value>(&h.path("storage.sock"), "unknown.storage.method", json!({}))
                .is_err(),
            "Unknown storage method accepted"
        );
        for params in [json!({}), json!({"key":"unknown","value":{}})] {
            ensure!(
                protocol::call::<Value>(&h.path("storage.sock"), "live.update", params).is_err(),
                "Invalid live sensor accepted"
            );
        }
        for sensor in [SensorId::Audio, SensorId::Activity] {
            h.start(sensor)?;
            let endpoint = h.path(&format!("{}.sock", sensor.name()));
            let discovery: Value = protocol::call(&endpoint, "rpc.discover", json!({}))?;
            ensure!(!discovery.is_null(), "Sensor discovery missing");
            ensure!(
                protocol::call::<Value>(&endpoint, "unknown.sensor.method", json!({})).is_err(),
                "Unknown sensor method accepted"
            );
            let status: Status = protocol::call(&endpoint, "sensor.status", json!({}))?;
            ensure!(
                status.phase == Phase::Running,
                "Rejected RPC stopped the sensor"
            );
        }
        ensure!(
            protocol::call::<Value>(&h.path("control.sock"), "unknown.control.method", json!({}))
                .is_err(),
            "Unknown control method accepted"
        );
    }
    Ok(())
}
struct Harness {
    dir: tempfile::TempDir,
    db: PathBuf,
    host: Option<Child>,
    storage: Option<Child>,
    real_audio: bool,
}
impl Harness {
    fn new() -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("wlk-sensors-")
            .tempdir_in("/private/tmp")?;
        let db = dir.path().join("test.sqlite");
        drop(Store::open(&db)?);
        Ok(Self {
            dir,
            db,
            host: None,
            storage: None,
            real_audio: false,
        })
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn spawn(&self, role: &str) -> Result<Child> {
        self.spawn_in(role, self.dir.path())
    }
    fn spawn_in(&self, role: &str, directory: &Path) -> Result<Child> {
        let mut command = Command::new(BIN);
        command
            .args(["--worklog-process", role])
            .arg(&self.db)
            .arg(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        if directory != self.dir.path() {
            command
                .arg("--events-socket")
                .arg(self.path("storage.sock"))
                .arg("--live-socket")
                .arg(self.path("storage.sock"));
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(&format!("{role}.log")))?;
        command.stderr(log);
        if self.real_audio {
            command.env_remove("WORKLOG_SENSOR_TEST").env(
                "WORKLOG_AUDIO_FIXTURE",
                std::fs::canonicalize(
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/asr/spoken.wav"),
                )?,
            );
        } else {
            command.env("WORKLOG_SENSOR_TEST", "1");
        }
        Ok(command.spawn()?)
    }
    fn launch(&mut self) -> Result<()> {
        self.host = Some(self.spawn("orchestrator")?);
        wait(|| {
            protocol::call::<Value>(
                &self.path("control.sock"),
                "initialize",
                json!({"protocol":1}),
            )
        })?;
        wait(|| {
            protocol::call::<Value>(
                &self.path("storage.sock"),
                "initialize",
                json!({"protocol":1}),
            )
        })?;
        Ok(())
    }
    fn statuses(&self) -> Result<std::collections::BTreeMap<SensorId, Status>> {
        let value: Value = protocol::call(&self.path("control.sock"), "sensors.list", json!({}))?;
        Ok(serde_json::from_value(value["status"].clone())?)
    }
    fn start(&self, sensor: SensorId) -> Result<Status> {
        let _: Value = protocol::call(
            &self.path("control.sock"),
            "sensor.start",
            Start {
                sensor,
                config: json!({}),
            },
        )?;
        wait(|| {
            let s = self.statuses()?.remove(&sensor).context("No sensor")?;
            ensure!(s.phase == Phase::Running, "Not running");
            Ok(s)
        })
    }
    fn stop(&self, sensor: SensorId) -> Result<()> {
        let _: Value = protocol::call(
            &self.path("control.sock"),
            "sensor.stop",
            json!({"sensor":sensor}),
        )?;
        wait(|| {
            ensure!(
                self.statuses()?
                    .get(&sensor)
                    .is_some_and(|s| s.phase == Phase::Stopped),
                "Not stopped"
            );
            Ok(())
        })
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        let _: Result<Value> =
            protocol::call(&self.path("control.sock"), "host.shutdown", json!({}));
        if self.host.is_none() {
            let _: Result<Value> =
                protocol::call(&self.path("storage.sock"), "host.shutdown", json!({}));
        }
        for child in [&mut self.host, &mut self.storage].into_iter().flatten() {
            let until = Instant::now() + Duration::from_secs(3);
            while child.try_wait().ok().flatten().is_none() && Instant::now() < until {
                thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn wait<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    wait_for(Duration::from_secs(15), &mut f)
}
fn wait_for<T>(duration: Duration, mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let until = Instant::now() + duration;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if Instant::now() >= until => return Err(e),
            _ => thread::sleep(Duration::from_millis(50)),
        }
    }
}
fn comment(id: &str) -> Durable {
    Durable::Comment {
        id: id.into(),
        time: chrono::Utc::now().timestamp_millis(),
        body: "Test note".into(),
    }
}
pub fn independent_sensors_restart_without_stopping_the_other_and_shutdown_drains() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    let activity = h.start(SensorId::Activity)?;
    assert_ne!(audio.pid, activity.pid);
    assert_ne!(audio.pid, h.host.as_ref().map(Child::id));
    let status = Command::new("/bin/kill")
        .arg("-KILL")
        .arg(audio.pid.context("Missing audio PID")?.to_string())
        .status()?;
    ensure!(status.success(), "Cannot crash test sensor");
    wait(|| {
        let states = h.statuses()?;
        let restarted = &states[&SensorId::Audio];
        ensure!(
            restarted.phase == Phase::Running && restarted.pid != audio.pid,
            "Not recovered yet"
        );
        assert_eq!(states[&SensorId::Activity].pid, activity.pid);
        Ok(())
    })?;
    h.stop(SensorId::Audio)?;
    assert_eq!(h.statuses()?[&SensorId::Activity].phase, Phase::Running);
    h.start(SensorId::Audio)?;
    h.stop(SensorId::Activity)?;
    assert_eq!(h.statuses()?[&SensorId::Audio].phase, Phase::Running);
    h.stop(SensorId::Audio)?;
    Ok(())
}
pub fn outbox_survives_missing_storage_and_lost_ack_does_not_duplicate_comments() -> Result<()> {
    let mut h = Harness::new()?;
    let endpoint = h.path("storage.sock");
    let out = Outbox::new(h.path("pending"), endpoint.clone())?;
    out.enqueue(&comment("same-command"))?;
    assert!(out.flush_one().is_err());
    assert!(out.pending());
    h.storage = Some(h.spawn("storage")?);
    wait(|| protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":1})))?;
    assert!(out.flush_one()?);
    assert!(!out.pending());
    // Model an acknowledgement lost after a successful commit, across restart.
    let _: Value = protocol::call(&endpoint, "events.publish", comment("same-command"))?;
    assert_eq!(Store::open_view(&h.db)?.timeline_entries()?.len(), 1);
    let cursor = Store::open_view(&h.db)?.change_cursor()?;
    let _: Value = protocol::call(&endpoint, "host.shutdown", json!({}))?;
    h.storage.take().unwrap().wait()?;
    h.storage = Some(h.spawn("storage")?);
    wait(|| protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":1})))?;
    out.enqueue(&comment("same-command"))?;
    assert!(out.flush_one()?);
    assert_eq!(Store::open_view(&h.db)?.change_cursor()?, cursor);
    Ok(())
}
pub fn storage_shutdown_acknowledgement_is_flushed_before_exit() -> Result<()> {
    let mut h = Harness::new()?;
    for attempt in 0..16 {
        h.storage = Some(h.spawn("storage")?);
        let endpoint = h.path("storage.sock");
        wait(|| protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":1})))?;
        let reply: Value = protocol::call(&endpoint, "host.shutdown", json!({}))
            .with_context(|| format!("Shutdown acknowledgement missing on attempt {attempt}"))?;
        assert_eq!(reply, json!(true));
        assert!(h.storage.take().unwrap().wait()?.success());
    }
    Ok(())
}
pub fn committed_cursor_feed_and_live_snapshots_have_separate_delivery_rules() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let endpoint = h.path("storage.sock");
    let start = Store::open_view(&h.db)?.change_cursor()?;
    for level in 0..100 {
        let _: Value = protocol::call(
            &endpoint,
            "live.update",
            json!({"key":"audio","value":{"level":level}}),
        )?;
    }
    assert_eq!(Store::open_view(&h.db)?.change_cursor()?, start);
    let live: Value = protocol::call(&endpoint, "live.snapshot", json!({}))?;
    assert_eq!(live["audio"]["level"], 99);
    let _: Value = protocol::call(&endpoint, "events.publish", comment("one"))?;
    let page: protocol::Page =
        protocol::call(&endpoint, "events.subscribe", json!({"cursor":start}))?;
    assert_eq!(page.changes.len(), 1);
    let again: protocol::Page =
        protocol::call(&endpoint, "events.subscribe", json!({"cursor":page.cursor}))?;
    assert!(again.changes.is_empty());
    assert!(protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":999})).is_err());
    let discovery: Value = protocol::call(&endpoint, "rpc.discover", json!({}))?;
    assert_eq!(discovery["openrpc"], "1.4.0");
    Ok(())
}
pub fn raw_activity_is_lossless_but_the_gui_projection_is_small() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let endpoint = h.path("storage.sock");
    let now = chrono::Utc::now();
    let event = team_up_gpui_spike::activity::ActivityPayload {
        event_id: "raw-detail".into(),
        time: now.timestamp_millis(),
        application: "Browser".into(),
        action: "accessibility".into(),
        metadata: json!({"event":{"notification":"AXTitleChanged"},"tree":"x".repeat(1000000)}),
        ..Default::default()
    };
    let _: Value = protocol::call(
        &endpoint,
        "events.publish",
        Durable::Activity(event.clone()),
    )?;
    let store = Store::open_view(&h.db)?;
    let display = store.display_activity("raw-detail")?;
    assert!(serde_json::to_vec(display.event.as_ref())?.len() < 1000);
    let details = store.activity_details(&[display])?;
    assert_eq!(*details[0].event, event);
    let _: Value = protocol::call(&endpoint, "events.publish", Durable::Activity(event))?;
    assert_eq!(
        store
            .activity_for_day(now.with_timezone(&chrono_tz::Europe::Berlin).date_naive())?
            .len(),
        1
    );
    Ok(())
}
pub fn protocol_rejects_truncated_or_oversized_frames_and_retains_unicode() -> Result<()> {
    let mut bytes = vec![];
    protocol::write_frame(&mut bytes, &json!({"text":"Grüße 🖖\nsecond line"}))?;
    assert_eq!(
        protocol::read_frame(&mut std::io::Cursor::new(bytes))?.unwrap()["text"],
        "Grüße 🖖\nsecond line"
    );
    assert!(protocol::read_frame(&mut std::io::Cursor::new(b"{\"text\":1}".to_vec())).is_err());
    assert!(
        protocol::read_frame(&mut std::io::Cursor::new(vec![
            b'x';
            protocol::MAX_FRAME + 1
        ]))
        .is_err()
    );
    Ok(())
}

pub fn storage_crash_recovers_while_both_sensor_pids_stay_the_same() -> Result<()> {
    storage_recovery(false)
}
pub fn adopted_storage_crash_recovers_without_replacing_active_sensors() -> Result<()> {
    storage_recovery(true)
}
fn storage_recovery(adopted: bool) -> Result<()> {
    let mut h = Harness::new()?;
    if adopted {
        h.storage = Some(h.spawn("storage")?);
        wait(|| {
            protocol::call::<Value>(&h.path("storage.sock"), "initialize", json!({"protocol":1}))
        })?;
    }
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    let activity = h.start(SensorId::Activity)?;
    let endpoint = h.path("storage.sock");
    let init: Value = protocol::call(&endpoint, "initialize", json!({"protocol":1}))?;
    let pid = init["pid"].as_u64().context("Storage PID")?;
    ensure!(
        Command::new("/bin/kill")
            .args(["-KILL", &pid.to_string()])
            .status()?
            .success(),
        "Cannot crash storage fixture"
    );
    if let Some(mut storage) = h.storage.take() {
        storage.wait()?;
    }
    let out = Outbox::new(h.path("storage-recovery"), endpoint.clone())?;
    out.enqueue(&comment("after-storage-crash"))?;
    wait(|| {
        let init: Value = protocol::call(&endpoint, "initialize", json!({"protocol":1}))?;
        ensure!(init["pid"] != pid, "Storage not restarted");
        ensure!(out.flush_one()?, "Nothing replayed");
        Ok(())
    })?;
    let states = h.statuses()?;
    assert_eq!(states[&SensorId::Audio].pid, audio.pid);
    assert_eq!(states[&SensorId::Activity].pid, activity.pid);
    assert_eq!(Store::open_view(&h.db)?.timeline_entries()?.len(), 1);
    Ok(())
}

pub fn gui_adapter_is_nonblocking_defaults_to_both_and_can_reconnect_to_running_sensors()
-> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    h.start(SensorId::Activity)?;
    let mut client = team_up_gpui_spike::host::Client::at(&h.db, h.dir.path().to_owned());
    assert_eq!(client.selected, [true, true]);
    wait(|| {
        let start = Instant::now();
        client.poll();
        ensure!(
            start.elapsed() < Duration::from_millis(50),
            "GUI poll waited for IPC"
        );
        ensure!(client.is_running(), "Awaiting running sensors");
        Ok(())
    })?;
    let before = Store::open_view(&h.db)?.change_cursor()?;
    client.comment(chrono::Utc::now().timestamp_millis(), "From GUI".into())?;
    wait(|| {
        client.poll();
        ensure!(client.take_changed(), "No committed change notification");
        Ok(())
    })?;
    assert!(Store::open_view(&h.db)?.change_cursor()? > before);
    client.select(SensorId::Audio, false, &AudioSettings::default())?;
    wait(|| {
        client.poll();
        ensure!(!client.audio_running(), "Audio still active");
        Ok(())
    })?;
    assert!(client.is_running());
    client.select(SensorId::Audio, true, &AudioSettings::default())?;
    wait(|| {
        client.poll();
        ensure!(
            client
                .statuses
                .get(&SensorId::Audio)
                .is_some_and(|s| s.phase == Phase::Running && s.pid != audio.pid),
            "Audio not restarted"
        );
        Ok(())
    })?;
    client.stop();
    wait(|| {
        client.poll();
        ensure!(
            !client.is_running() && !client.is_finishing(),
            "Not drained"
        );
        Ok(())
    })?;
    client.close();
    wait(|| {
        client.poll();
        ensure!(client.closed(), "Host close not acknowledged");
        Ok(())
    })?;
    Ok(())
}

pub fn real_fixture_crosses_sensor_process_storage_and_gui_subscription() -> Result<()> {
    for model in team_up_gpui_spike::local_audio::ModelChoice::ALL {
        real_fixture_for_model(model)
            .with_context(|| format!("{} sensor fixture failed", model.short_name()))?;
    }
    Ok(())
}
pub fn real_fixture_for_model(model: team_up_gpui_spike::local_audio::ModelChoice) -> Result<()> {
    let mut h = Harness::new()?;
    h.real_audio = true;
    h.launch()?;
    let mut client = team_up_gpui_spike::host::Client::at(&h.db, h.dir.path().to_owned());
    let _: Value = protocol::call(
        &h.path("control.sock"),
        "sensor.start",
        Start {
            sensor: SensorId::Audio,
            config: serde_json::to_value(AudioSettings {
                model,
                ..Default::default()
            })?,
        },
    )?;
    let until = Instant::now() + Duration::from_secs(90);
    let mut saw_live = false;
    let mut saw_final = false;
    while Instant::now() < until {
        for event in client.poll() {
            if matches!(
                event,
                team_up_gpui_spike::host::client::Event::Transcript(_)
            ) {
                saw_final = true;
            }
        }
        saw_live |= client
            .drafts()
            .iter()
            .any(|d| !d.text.is_empty() && d.text != "Listening…");
        if saw_final
            && (saw_live || model != team_up_gpui_spike::local_audio::ModelChoice::Nemotron)
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        saw_live || model != team_up_gpui_spike::local_audio::ModelChoice::Nemotron,
        "No live fixture transcript reached the subscriber; sensor log: {}",
        std::fs::read_to_string(h.path("audio.log")).unwrap_or_default()
    );
    ensure!(
        saw_final,
        "No persisted final fixture utterance reached the subscriber"
    );
    h.stop(SensorId::Audio)?;
    let store = Store::open_view(&h.db)?;
    let messages = store.utterances()?;
    ensure!(
        messages
            .iter()
            .map(|u| u.text.split_whitespace().count())
            .sum::<usize>()
            >= 4,
        "Insufficient real fixture words"
    );
    let segment = store.segment_for_message(messages[0].id)?;
    assert!(segment.end > segment.start);
    let _: Value = protocol::call(
        &h.path("storage.sock"),
        "events.publish",
        Durable::Utterance(segment),
    )?;
    assert_eq!(Store::open_view(&h.db)?.utterances()?.len(), messages.len());
    Ok(())
}

pub fn restarted_orchestrator_adopts_existing_sensors() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    let activity = h.start(SensorId::Activity)?;
    let mut old = h.host.take().context("Missing orchestrator")?;
    old.kill()?;
    old.wait()?;
    h.host = Some(h.spawn("orchestrator")?);
    wait(|| {
        let states = h.statuses()?;
        ensure!(
            states[&SensorId::Audio].phase == Phase::Running
                && states[&SensorId::Activity].phase == Phase::Running,
            "Sensors not adopted"
        );
        assert_eq!(states[&SensorId::Audio].pid, audio.pid);
        assert_eq!(states[&SensorId::Activity].pid, activity.pid);
        Ok(())
    })?;
    h.stop(SensorId::Audio)?;
    assert_eq!(h.statuses()?[&SensorId::Activity].pid, activity.pid);
    h.stop(SensorId::Activity)?;
    Ok(())
}

pub fn paused_gui_does_not_block_durable_publishing() -> Result<()> {
    let mut h = Harness::new()?;
    h.launch()?;
    let audio = h.start(SensorId::Audio)?;
    let activity = h.start(SensorId::Activity)?;
    let mut client = team_up_gpui_spike::host::Client::at(&h.db, h.dir.path().to_owned());
    wait(|| {
        client.poll();
        ensure!(client.is_running(), "Awaiting initial status");
        Ok(())
    })?;
    // Deliberately do not poll the GUI while filling its bounded notification queue.
    for i in 0..600 {
        let _: Value = protocol::call(
            &h.path("storage.sock"),
            "events.publish",
            comment(&format!("gui-paused-{i}")),
        )?;
    }
    assert_eq!(Store::open_view(&h.db)?.timeline_entries()?.len(), 600);
    let states = h.statuses()?;
    assert_eq!(states[&SensorId::Audio].pid, audio.pid);
    assert_eq!(states[&SensorId::Activity].pid, activity.pid);
    client.poll();
    client.stop();
    wait(|| {
        client.poll();
        ensure!(
            !client.is_running() && !client.is_finishing(),
            "Stop not drained after GUI resumed"
        );
        Ok(())
    })?;
    client.close();
    wait(|| {
        client.poll();
        ensure!(client.closed(), "Close not acknowledged");
        Ok(())
    })?;
    Ok(())
}

pub fn standalone_sensor_publishes_to_configured_endpoints() -> Result<()> {
    let mut h = Harness::new()?;
    h.storage = Some(h.spawn("storage")?);
    let endpoint = h.path("storage.sock");
    wait(|| protocol::call::<Value>(&endpoint, "initialize", json!({"protocol":1})))?;
    let out = Outbox::new(
        team_up_gpui_spike::host::outbox_dir(&h.db).join("audio"),
        endpoint.clone(),
    )?;
    out.enqueue(&comment("custom-destination"))?;
    let sensor_dir = h.path("standalone");
    std::fs::create_dir_all(&sensor_dir)?;
    let mut child = Command::new(BIN)
        .args(["--worklog-process", "audio"])
        .arg(&h.db)
        .arg(&sensor_dir)
        .arg("--events-socket")
        .arg(&endpoint)
        .arg("--live-socket")
        .arg(&endpoint)
        .env("WORKLOG_SENSOR_TEST", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> Result<()> {
        wait(|| {
            ensure!(
                Store::open_view(&h.db)?.timeline_entries()?.len() == 1,
                "Event did not reach configured destination"
            );
            let live: Value = protocol::call(&endpoint, "live.snapshot", json!({}))?;
            ensure!(
                live["audio"]["phase"] == "running",
                "Live state did not reach configured destination"
            );
            Ok(())
        })?;
        let _: Value = protocol::call(&sensor_dir.join("audio.sock"), "sensor.stop", json!({}))?;
        wait(|| {
            ensure!(child.try_wait()?.is_some(), "Sensor did not drain and stop");
            Ok(())
        })?;
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub fn shutdown_finishes_when_owned_or_adopted_storage_has_already_failed() -> Result<()> {
    for adopted in [false, true] {
        let mut h = Harness::new()?;
        if adopted {
            h.storage = Some(h.spawn("storage")?);
            wait(|| {
                protocol::call::<Value>(
                    &h.path("storage.sock"),
                    "initialize",
                    json!({"protocol":1}),
                )
            })?;
        }
        h.launch()?;
        let initialized: Value =
            protocol::call(&h.path("storage.sock"), "initialize", json!({"protocol":1}))?;
        let pid = initialized["pid"]
            .as_u64()
            .context("Missing private storage PID")?;
        ensure!(
            Command::new("/bin/kill")
                .args(["-KILL", &pid.to_string()])
                .status()?
                .success(),
            "Cannot stop private storage fixture"
        );
        if let Some(mut storage) = h.storage.take() {
            storage.wait()?;
        }
        let _: Value = protocol::call(&h.path("control.sock"), "host.shutdown", json!({}))?;
        wait(|| {
            ensure!(
                h.host
                    .as_mut()
                    .context("No private host")?
                    .try_wait()?
                    .is_some_and(|exit| exit.success()),
                "Host remained stuck closing after storage failed"
            );
            Ok(())
        })?;
        ensure!(
            Store::open_view(&h.db)?.timeline_entries()?.is_empty(),
            "Closing created unexpected timeline data"
        );
    }
    Ok(())
}

pub fn shutdown_retries_a_temporary_storage_rejection_before_exiting() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut h = Harness::new()?;
    let shutdowns = Arc::new(AtomicUsize::new(0));
    let observed = shutdowns.clone();
    let _storage = canned_endpoint::Endpoint::serve(
        &h.path("storage.sock"),
        move |method, params| match method {
            "initialize" => {
                ensure!(params["protocol"] == 1, "Wrong protocol");
                Ok(json!({"protocol":1}))
            }
            "host.shutdown" => {
                let attempt = observed.fetch_add(1, Ordering::Relaxed);
                ensure!(
                    attempt >= 2,
                    "Storage is still finishing its current transaction"
                );
                Ok(json!(true))
            }
            _ => anyhow::bail!("Unexpected adopted-storage method: {method}"),
        },
    )?;
    h.launch()?;
    let _: Value = protocol::call(&h.path("control.sock"), "host.shutdown", json!({}))?;
    wait(|| {
        let exit = h
            .host
            .as_mut()
            .context("Missing private host")?
            .try_wait()?
            .context("Still finishing")?;
        ensure!(exit.success(), "Shutdown failed: {exit}");
        Ok(())
    })?;
    ensure!(
        shutdowns.load(Ordering::Relaxed) == 3,
        "Shutdown did not retry exactly the two temporary rejections"
    );
    ensure!(
        !h.path("storage.log").exists(),
        "Host replaced the adopted store during shutdown"
    );
    ensure!(
        Store::open_view(&h.db)?.timeline_entries()?.is_empty(),
        "Shutdown created timeline data"
    );
    Ok(())
}
