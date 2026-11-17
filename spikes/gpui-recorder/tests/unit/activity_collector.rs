use super::*;
use std::time::{Duration, Instant};

fn collector() -> Result<StartedCapture> {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", r#"printf '%s\n' '{"type":"status","authorized":true}' 'not JSON'; exec /bin/cat >/dev/null"#]);
    Capture::start_collector_with(command)
}

#[test]
fn a_rejected_startup_thread_reports_a_queued_restart_once_and_allows_a_later_retry() -> Result<()>
{
    let mut capture = Capture::default();
    capture.startup_launcher = StartupLauncher(|_| {
        Err(std::io::Error::other(
            "Canned activity startup thread unavailable",
        ))
    });
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = called.clone();
    let error = capture
        .begin_start(move || {
            observed.store(true, std::sync::atomic::Ordering::SeqCst);
            anyhow::bail!("Rejected job must never run")
        })
        .unwrap_err();
    assert!(error.is::<std::io::Error>());
    assert_eq!(
        error.to_string(),
        "Canned activity startup thread unavailable"
    );
    assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
    assert!(capture.starting.is_none());
    assert!(capture.is_finished());
    assert!(capture.poll().is_empty());
    capture.restart_requested = true;
    assert!(
        matches!(capture.poll().as_slice(), [CaptureMessage::Error(message)]
        if message == "Canned activity startup thread unavailable")
    );
    assert!(!capture.restart_requested);
    assert!(capture.is_finished());
    assert!(
        capture.poll().is_empty(),
        "Failed startup retried without a request"
    );

    capture.startup_launcher = StartupLauncher::default();
    capture.begin_start(collector)?;
    let until = Instant::now() + Duration::from_secs(5);
    let mut messages = vec![];
    while messages.len() < 2 {
        messages.extend(capture.poll());
        anyhow::ensure!(
            Instant::now() < until,
            "Retry did not start the canned collector"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(messages[0], CaptureMessage::Status(true)));
    assert!(capture.child.is_some());
    capture.stop();
    while !capture.is_finished() {
        capture.poll();
        anyhow::ensure!(Instant::now() < until, "Retried collector did not finish");
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn real_collector_pipe_preserves_status_decode_failures_and_drains_on_stop() -> Result<()> {
    let mut capture = Capture::default();
    capture.begin_start(collector)?;
    assert!(!capture.is_finished());
    // A repeated start during preparation must reuse its pending worker.
    capture.begin_start(|| anyhow::bail!("Must not launch twice"))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut messages = vec![];
    while messages.len() < 2 {
        messages.extend(capture.poll());
        assert!(
            Instant::now() < deadline,
            "Collector did not emit its frames"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(messages[0], CaptureMessage::Status(true)));
    assert!(matches!(&messages[1], CaptureMessage::Error(e) if e.contains("not JSON")));
    assert!(capture.child.is_some());
    capture.begin_start(|| anyhow::bail!("Must not replace a live collector"))?;
    assert!(capture.restart_requested);
    capture.stop();
    assert!(!capture.restart_requested);
    while !capture.is_finished() {
        capture.poll();
        assert!(
            Instant::now() < deadline,
            "Collector did not finish after stdin closed"
        );
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn late_collector_is_stopped_after_cancellation_and_dead_workers_report_a_problem() -> Result<()> {
    let (tx, starting) = mpsc::channel();
    let mut capture = Capture::default();
    capture.starting = Some(starting);
    capture.stop();
    tx.send(Ok(collector()?))
        .map_err(|_| anyhow::anyhow!("Startup receiver closed"))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !capture.is_finished() {
        capture.poll();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let (tx, starting) = mpsc::channel();
    capture.starting = Some(starting);
    drop(tx);
    assert!(
        matches!(capture.poll().as_slice(), [CaptureMessage::Error(e)] if e.contains("worker stopped"))
    );
    assert!(capture.is_finished());
    Ok(())
}

fn permission_helper(script: &str) -> Result<(tempfile::TempDir, PathBuf)> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let path = directory
        .path()
        .join("Helper.app/Contents/MacOS/permission");
    std::fs::create_dir_all(path.parent().context("No helper directory")?)?;
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok((directory, path))
}

fn permission_messages(capture: &mut Capture, count: usize) -> Vec<CaptureMessage> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut messages = vec![];
    while messages.len() < count {
        messages.extend(capture.poll());
        assert!(
            Instant::now() < deadline,
            "Permission worker stopped reporting"
        );
        thread::sleep(Duration::from_millis(1));
    }
    messages
}

#[test]
fn accessibility_request_reports_permission_transitions_and_launcher_failures() -> Result<()> {
    let (_directory, helper) = permission_helper(
        r#"printf '%s\n' '{"type":"status","authorized":false}' '{"type":"status","authorized":true}'"#,
    )?;
    let mut capture = Capture::default();
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 0"]);
    capture.request_accessibility_with(helper.clone(), open)?;
    assert!(matches!(
        permission_messages(&mut capture, 2).as_slice(),
        [CaptureMessage::Status(false), CaptureMessage::Status(true)]
    ));
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 1"]);
    capture.request_accessibility_with(helper.clone(), open)?;
    assert!(
        matches!(permission_messages(&mut capture, 1).as_slice(), [CaptureMessage::Error(e)] if e.contains("could not open"))
    );
    capture.request_accessibility_with(helper, Command::new("/worklog/missing-launcher"))?;
    assert!(matches!(
        permission_messages(&mut capture, 1).as_slice(),
        [CaptureMessage::Error(_)]
    ));
    assert!(
        capture
            .request_accessibility_with(PathBuf::from("helper"), Command::new("/bin/false"))
            .is_err()
    );
    Ok(())
}

#[test]
fn a_malformed_permission_frame_reaps_its_watcher_and_exits_are_reported() -> Result<()> {
    let (_directory, helper) = permission_helper(
        r#"printf '%s' "$$" > "${0%/*}/pid"
printf '%s\n' 'not JSON'
exec /bin/sleep 10"#,
    )?;
    let mut capture = Capture::default();
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 0"]);
    capture.request_accessibility_with(helper.clone(), open)?;
    assert!(matches!(
        permission_messages(&mut capture, 1).as_slice(),
        [CaptureMessage::Error(_)]
    ));
    let pid = std::fs::read_to_string(helper.with_file_name("pid"))?;
    assert!(
        !Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()?
            .success(),
        "Malformed watcher was left running"
    );
    let (_directory, helper) = permission_helper("exit 1")?;
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 0"]);
    capture.request_accessibility_with(helper.clone(), open)?;
    assert!(
        matches!(permission_messages(&mut capture, 1).as_slice(), [CaptureMessage::Error(e)] if e.contains("status check failed"))
    );
    std::fs::remove_file(&helper)?;
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 0"]);
    capture.request_accessibility_with(helper, open)?;
    assert!(matches!(
        permission_messages(&mut capture, 1).as_slice(),
        [CaptureMessage::Error(_)]
    ));
    Ok(())
}

#[test]
fn unknown_native_frames_keep_payload_identity_time_and_source() -> Result<()> {
    let raw = serde_json::json!({"type":"future_os_event","children":[{"value":"retained"}]});
    let before = chrono::Utc::now().timestamp_millis();
    let CaptureMessage::Activity(event) = parse_message(&raw.to_string())? else {
        anyhow::bail!("Unknown native frame was dropped");
    };
    let after = chrono::Utc::now().timestamp_millis();
    uuid::Uuid::parse_str(&event.event_id)?;
    assert!((before..=after).contains(&event.time));
    assert_eq!(event.application, "macOS");
    assert_eq!(event.action, "native_event");
    assert_eq!(event.metadata, raw);
    Ok(())
}

#[test]
fn helper_installation_retries_failed_signing_and_repairs_changed_bundles() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let mut denied = Command::new("/bin/sh");
    denied.args(["-c", "echo signing-denied >&2; exit 1"]);
    let error = install_helper_with(dir.path(), b"version-one", denied).unwrap_err();
    assert!(error.to_string().contains("signing-denied"));
    let stamp = dir.path().join("activity-source-fingerprint");
    assert!(!stamp.exists(), "Failed signing was recorded as installed");
    let path = install_helper_with(dir.path(), b"version-one", Command::new("/usr/bin/true"))?;
    assert_eq!(std::fs::read(&path)?, b"version-one");
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        std::fs::metadata(dir.path())?.permissions().mode() & 0o777,
        0o700
    );
    let first = std::fs::read_to_string(&stamp)?;
    assert_eq!(
        install_helper_with(dir.path(), b"version-one", Command::new("/missing/signer"))?,
        path,
        "Unchanged helper should not invoke signing"
    );
    let plist = path
        .parent()
        .context("Missing executable folder")?
        .parent()
        .context("Missing Contents")?
        .join("Info.plist");
    std::fs::write(&plist, "damaged")?;
    install_helper_with(dir.path(), b"version-one", Command::new("/usr/bin/true"))?;
    assert_eq!(std::fs::read_to_string(&plist)?, HELPER_PLIST);
    install_helper_with(dir.path(), b"version-two", Command::new("/usr/bin/true"))?;
    assert_eq!(std::fs::read(&path)?, b"version-two");
    assert_ne!(std::fs::read_to_string(&stamp)?, first);
    std::fs::write(&stamp, "bad fingerprint")?;
    assert!(
        install_helper_with(dir.path(), b"version-two", Command::new("/missing/signer"))
            .unwrap_err()
            .to_string()
            .contains("Could not sign")
    );
    let blocked = dir.path().join("blocked");
    std::fs::write(&blocked, "file")?;
    assert!(install_helper_with(&blocked, b"bytes", Command::new("/usr/bin/true")).is_err());
    Ok(())
}

#[test]
fn permission_status_accepts_only_successful_well_formed_status_frames() -> Result<()> {
    for allowed in [false, true] {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            if allowed {
                "printf '%s' '{\"type\":\"status\",\"authorized\":true}'"
            } else {
                "printf '%s' '{\"type\":\"status\",\"authorized\":false}'"
            },
        ]);
        assert_eq!(accessibility_status_with(command)?, allowed);
    }
    for script in [
        "exit 1",
        "printf 'not-json'",
        "printf '%s' '{\"type\":\"status\"}'",
        "printf '%s' '{\"type\":\"error\",\"message\":\"denied\"}'",
        "printf '\\377'",
    ] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        assert!(
            accessibility_status_with(command).is_err(),
            "Accepted invalid permission reply: {script}"
        );
    }
    assert!(accessibility_status_with(Command::new("/missing/helper")).is_err());
    Ok(())
}

#[test]
fn native_helper_installation_and_early_errors_are_isolated_from_the_users_home() -> Result<()> {
    const CASE: &str = "WORKLOG_NATIVE_ACTIVITY_HELPER_CASE";
    if let Ok(case) = std::env::var(CASE) {
        if case == "install" {
            use std::os::unix::fs::PermissionsExt;
            let path = helper_path()?;
            assert!(path.is_file());
            assert_eq!(
                std::fs::metadata(&path)?.permissions().mode() & 0o777,
                0o755
            );
            let modified = std::fs::metadata(&path)?.modified()?;
            assert_eq!(helper_path()?, path);
            assert_eq!(
                std::fs::metadata(&path)?.modified()?,
                modified,
                "An unchanged helper was reinstalled"
            );
            let bundle = path
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .context("Missing helper bundle")?;
            let verification = Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(bundle)
                .output()?;
            anyhow::ensure!(
                verification.status.success(),
                "Native helper signature: {}",
                String::from_utf8_lossy(&verification.stderr)
            );
            // This command reads trust status only. It does not request access,
            // activate an app, or start the activity collector.
            let _authorized = accessibility_status()?;
        } else {
            assert!(matches!(case.as_str(), "missing-home" | "blocked-home"));
            assert!(helper_path().is_err());
            assert!(accessibility_status().is_err());
            let mut capture = Capture::default();
            assert!(capture.request_accessibility().is_err());
            capture.start()?;
            let until = Instant::now() + Duration::from_secs(5);
            let mut messages = vec![];
            while !capture.is_finished() {
                messages.extend(capture.poll());
                anyhow::ensure!(
                    Instant::now() < until,
                    "Native helper startup did not resolve"
                );
                thread::sleep(Duration::from_millis(1));
            }
            assert!(
                matches!(messages.as_slice(), [CaptureMessage::Error(error)] if !error.is_empty())
            );
            // A queued restart must be consumed once after the previous worker exits.
            capture.restart_requested = true;
            assert!(capture.poll().is_empty());
            assert!(!capture.restart_requested);
            assert!(!capture.is_finished());
            let until = Instant::now() + Duration::from_secs(5);
            let mut retried = vec![];
            while !capture.is_finished() {
                retried.extend(capture.poll());
                anyhow::ensure!(Instant::now() < until, "Queued restart did not resolve");
                thread::sleep(Duration::from_millis(1));
            }
            assert!(
                matches!(retried.as_slice(), [CaptureMessage::Error(error)] if !error.is_empty())
            );
            assert!(
                capture.poll().is_empty(),
                "Failed restart retried without a request"
            );
            capture.stop();
            use crate::host::sensor::Sensor;
            let root = PathBuf::from(
                std::env::var_os("WORKLOG_HELPER_TEST_ROOT")
                    .context("Missing isolated test root")?,
            );
            let mut runtime =
                crate::slices::activity::runtime::Runtime::new(&root.join("activity.sqlite"))?;
            let until = Instant::now() + Duration::from_secs(5);
            let error = loop {
                if let Err(error) = runtime.poll() {
                    break error;
                }
                anyhow::ensure!(
                    Instant::now() < until,
                    "Activity runtime hid collector startup failure"
                );
                thread::sleep(Duration::from_millis(1));
            };
            assert!(error.to_string().contains("Activity collector stopped"));
            assert!(runtime.status().error.is_some());
            runtime.stop();
            assert!(runtime.finished());
        }
        return Ok(());
    }
    let test = format!(
        "{}::native_helper_installation_and_early_errors_are_isolated_from_the_users_home",
        module_path!()
            .split_once("::")
            .context("Missing test module")?
            .1
    );
    for case in ["install", "missing-home", "blocked-home"] {
        let directory = tempfile::tempdir()?;
        let home = directory.path().join("home");
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &test, "--nocapture"])
            .env(CASE, case)
            .env("HOME", &home)
            .env("WORKLOG_HELPER_TEST_ROOT", directory.path())
            .env_remove("WORKLOG_SENSOR_TEST");
        if case == "missing-home" {
            command.env_remove("HOME");
        }
        if case == "blocked-home" {
            std::fs::write(home, b"not a directory")?;
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Helper case {case}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn activity_group_summaries_and_detail_exports_preserve_the_complete_payload() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let entry = |id, time, action: &str| ActivityEntry {
        id,
        event: Arc::new(ActivityPayload {
            event_id: format!("event-{id}"),
            time,
            application: "Chrome".into(),
            bundle_id: "com.google.Chrome".into(),
            action: action.into(),
            window: "A page".into(),
            metadata: serde_json::json!({"AXChildren":[{"value":"deep original value"}]}),
            extra: [(
                "unknown_attribute".into(),
                serde_json::json!({"nested":[1,2,3]}),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        }),
    };
    let entries = vec![
        entry(1, 1000, "application"),
        entry(2, 2000, "value_changed"),
    ];
    let empty = ActivityGroup { entries: vec![] };
    assert_eq!(empty.id(), 0);
    assert_eq!(empty.time(), 0);
    let one = ActivityGroup {
        entries: vec![entries[0].clone()],
    };
    assert_eq!(one.summary(), "Switched to Chrome");
    let group = ActivityGroup {
        entries: entries.clone(),
    };
    assert_eq!(group.id(), 1);
    assert_eq!(group.time(), 1000);
    assert_eq!(group.summary(), "Chrome · 2 events");
    assert_eq!(groups(&entries).len(), 1);
    let directory = tempfile::tempdir()?;
    let output = write_details(directory.path(), &entries)?;
    assert_eq!(
        std::fs::metadata(directory.path())?.permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&output)?.permissions().mode() & 0o777,
        0o600
    );
    let bytes = std::fs::read(&output)?;
    assert_eq!(bytes.last(), Some(&b'\n'));
    let value: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(value[0]["id"], 1);
    assert_eq!(
        value[1]["event"],
        serde_json::to_value(entries[1].event.as_ref())?
    );
    assert!(write_details(directory.path(), &[]).is_err());
    let blocked = directory.path().join("file");
    std::fs::write(&blocked, b"blocked")?;
    assert!(write_details(&blocked, &entries).is_err());
    Ok(())
}

#[test]
fn collector_pipe_errors_and_dropped_consumers_do_not_leave_workers_running() -> Result<()> {
    use std::io::Write;
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "printf '\\377\\n'"]);
    let StartedCapture {
        mut child,
        events,
        reader,
    } = Capture::start_collector_with(command)?;
    assert!(
        matches!(events.recv_timeout(Duration::from_secs(2))?,CaptureMessage::Error(message) if message.contains("UTF-8"))
    );
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("Pipe reader panicked"))?;
    assert!(child.wait()?.success());

    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "read trigger; printf '%s\\n' '{\"type\":\"status\",\"authorized\":true}'",
    ]);
    let StartedCapture {
        mut child,
        events,
        reader,
    } = Capture::start_collector_with(command)?;
    drop(events);
    child
        .stdin
        .as_mut()
        .context("No collector stdin")?
        .write_all(b"go\n")?;
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("Dropped consumer panicked its reader"))?;
    assert!(child.wait()?.success());
    Ok(())
}

#[test]
fn dropping_active_capture_terminates_and_reaps_its_child() -> Result<()> {
    let mut capture = Capture::default();
    capture.begin_start(collector)?;
    let until = Instant::now() + Duration::from_secs(2);
    while capture.child.is_none() {
        capture.poll();
        anyhow::ensure!(Instant::now() < until, "Collector startup stalled");
        thread::sleep(Duration::from_millis(1));
    }
    let pid = capture.child.as_ref().context("Missing collector")?.id();
    drop(capture);
    assert!(
        !Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()?
            .success()
    );
    Ok(())
}

#[test]
fn focus_journey_rows_change_for_a_new_target_or_role_but_group_repeated_notifications() {
    let entry = |id, target: &str, role: &str| ActivityEntry {
        id,
        event: Arc::new(ActivityPayload {
            event_id: format!("focus-{id}"),
            time: id * 1000,
            application: "Chrome".into(),
            window: "Current page".into(),
            action: "focus".into(),
            target: target.into(),
            role: role.into(),
            ..Default::default()
        }),
    };
    let entries = [
        entry(1, "Search", "AXTextField"),
        entry(2, "Search", "AXTextField"),
        entry(3, "Search", "AXButton"),
        entry(4, "Submit", "AXButton"),
    ];
    let groups = journey_groups(&entries);
    assert_eq!(groups.len(), 3);
    assert_eq!(
        groups[0].entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(groups[1].entries[0].id, 3);
    assert_eq!(groups[2].entries[0].id, 4);
}

#[test]
fn dropping_permission_updates_reaps_the_permission_watcher() -> Result<()> {
    let (_directory, helper) = permission_helper(
        r#"printf '%s' "$$" > "${0%/*}/pid"
while [ ! -f "${0%/*}/continue" ]; do /bin/sleep 0.01; done
printf '%s\n' '{"type":"status","authorized":true}'
exec /bin/sleep 10"#,
    )?;
    let mut capture = Capture::default();
    let mut open = Command::new("/bin/sh");
    open.args(["-c", "exit 0"]);
    capture.request_accessibility_with(helper.clone(), open)?;
    drop(capture.permission_events.take());
    let pid_file = helper.with_file_name("pid");
    let until = Instant::now() + Duration::from_secs(2);
    let pid = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
        {
            break pid.to_string();
        }
        anyhow::ensure!(Instant::now() < until, "Watcher did not publish its PID");
        thread::sleep(Duration::from_millis(1));
    };
    std::fs::write(helper.with_file_name("continue"), b"go")?;
    loop {
        if !Command::new("/bin/kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            break;
        }
        anyhow::ensure!(
            Instant::now() < until,
            "Dropped permission watcher was left running"
        );
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn capture_boundaries_stay_separate_from_same_app_actions_in_both_activity_groupings() {
    for marker in ["capture_started", "capture_stopped"] {
        let entries: Vec<_> = ["application", marker, "clicked", "focused"]
            .into_iter()
            .enumerate()
            .map(|(i, action)| ActivityEntry {
                id: i as i64 + 1,
                event: Arc::new(ActivityPayload {
                    event_id: format!("own-{i}"),
                    time: 1000 + i as i64 * 1000,
                    application: "Worklog".into(),
                    bundle_id: "com.hellpat.worklog".into(),
                    window: "Today's timeline".into(),
                    action: action.into(),
                    ..Default::default()
                }),
            })
            .collect();
        for group in [groups, app_groups] {
            let grouped = group(&entries);
            let ids: Vec<Vec<_>> = grouped
                .iter()
                .map(|g| g.entries.iter().map(|e| e.id).collect())
                .collect();
            assert_eq!(
                ids,
                [vec![1], vec![2], vec![3, 4]],
                "Merged across {marker}"
            );
            assert_eq!(grouped[1].entries[0].event.action, marker);
        }
    }
}
