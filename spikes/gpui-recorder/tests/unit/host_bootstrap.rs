use super::*;
use crate::local_audio::canned::Clock;
use std::{cell::Cell, time::Duration};

#[test]
fn private_process_arguments_are_checked_before_running_a_role() -> Result<()> {
    let args = |values: &[&str]| {
        values
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
    };
    for values in [vec!["worklog"], vec!["worklog", "read"], vec![]] {
        assert!(!dispatch_with(&args(&values), |_, _, _| anyhow::bail!(
            "Must not run"
        ))?);
    }
    for (values, error) in [
        (vec!["worklog", "--worklog-process"], "Missing process role"),
        (
            vec!["worklog", "--worklog-process", "audio"],
            "Missing database",
        ),
        (
            vec!["worklog", "--worklog-process", "audio", "db"],
            "Missing runtime directory",
        ),
    ] {
        assert_eq!(
            dispatch_with(&args(&values), |_, _, _| anyhow::bail!("Must not run"))
                .unwrap_err()
                .to_string(),
            error
        );
    }
    for role in ["audio", "activity", "storage", "orchestrator"] {
        assert!(dispatch_with(
            &args(&["worklog", "--worklog-process", role, "db", "runtime"]),
            |actual, db, dir| {
                assert_eq!(actual, role);
                assert_eq!(db, Path::new("db"));
                assert_eq!(dir, Path::new("runtime"));
                Ok(())
            }
        )?);
    }
    assert_eq!(
        dispatch_with(
            &args(&["worklog", "--worklog-process", "audio", "db", "runtime"]),
            |_, _, _| anyhow::bail!("Failed to bind")
        )
        .unwrap_err()
        .to_string(),
        "Failed to bind"
    );
    Ok(())
}

#[test]
fn host_bootstrap_reuses_running_services_and_retries_until_ready() -> Result<()> {
    let time = Clock::default();
    let dir = Path::new("runtime");
    let calls = Cell::new(0);
    assert_eq!(
        ensure_at(
            dir,
            |endpoint| {
                let expected = if calls.get() == 0 {
                    "control.sock"
                } else {
                    "storage.sock"
                };
                assert_eq!(endpoint, dir.join(expected));
                calls.set(calls.get() + 1);
                Ok(())
            },
            || anyhow::bail!("Must reuse existing services"),
            &time
        )?,
        dir
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(time.elapsed(), Duration::ZERO);
    calls.set(0);
    let launches = Cell::new(0);
    assert_eq!(
        ensure_at(
            dir,
            |_| {
                calls.set(calls.get() + 1);
                if calls.get() < 4 {
                    anyhow::bail!("Starting");
                }
                Ok(())
            },
            || {
                launches.set(launches.get() + 1);
                Ok(())
            },
            &time
        )?,
        dir
    );
    assert_eq!(calls.get(), 4);
    assert_eq!(launches.get(), 1);
    assert_eq!(time.elapsed(), Duration::from_millis(100));
    Ok(())
}

#[test]
fn bootstrap_launch_failures_and_startup_deadlines_are_reported_without_real_waits() {
    let time = Clock::default();
    let dir = Path::new("runtime");
    let error = ensure_at(
        dir,
        |_| anyhow::bail!("Offline"),
        || anyhow::bail!("Cannot spawn"),
        &time,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Cannot spawn");
    assert_eq!(time.elapsed(), Duration::ZERO);
    let error = ensure_at(dir, |_| anyhow::bail!("Offline"), || Ok(()), &time).unwrap_err();
    assert_eq!(error.to_string(), "Worklog storage startup timed out");
    assert_eq!(time.elapsed(), Duration::from_secs(90));
}

#[test]
fn process_launch_rotates_private_logs_and_preserves_role_arguments() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir()?;
    let executable = directory.path().join("canned-process");
    std::fs::write(&executable, "#!/bin/sh\nprintf '%s\\n' \"$@\" >&2\n")?;
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))?;
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime)?;
    let log = runtime.join("audio.log");
    std::fs::File::create(&log)?.set_len(1024 * 1024 + 1)?;
    let db = directory.path().join("db.sqlite");
    let mut child = spawn_with_executable("audio", &db, &runtime, &executable)?;
    assert!(child.wait()?.success());
    let lines = std::fs::read_to_string(&log)?;
    assert_eq!(
        lines.lines().collect::<Vec<_>>(),
        vec![
            "--worklog-process",
            "audio",
            db.to_str().context("DB path")?,
            runtime.to_str().context("Runtime path")?
        ]
    );
    assert_eq!(
        std::fs::metadata(log.with_extension("previous.log"))?.len(),
        1024 * 1024 + 1
    );
    assert_eq!(std::fs::metadata(&log)?.permissions().mode() & 0o777, 0o600);
    std::fs::File::create(&log)?.set_len(1024 * 1024)?;
    assert!(
        spawn_with_executable("audio", &db, &runtime, &executable)?
            .wait()?
            .success()
    );
    assert_eq!(
        std::fs::metadata(log.with_extension("previous.log"))?.len(),
        1024 * 1024 + 1,
        "A log at exactly the budget was rotated early"
    );
    assert!(spawn_with_executable("audio", &db, &executable, &executable).is_err());
    assert!(
        spawn_with_executable(
            "audio",
            &db,
            &runtime,
            Path::new("/worklog/missing-executable")
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn runtime_paths_are_stable_across_database_creation_and_symlinks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("day.sqlite");
    let first = runtime_dir(&db)?;
    std::fs::write(&db, [])?;
    assert_eq!(runtime_dir(&db)?, first);
    let link = dir.path().join("alias.sqlite");
    std::os::unix::fs::symlink(&db, &link)?;
    assert_eq!(runtime_dir(&link)?, first);
    assert_ne!(runtime_dir(&dir.path().join("different.sqlite"))?, first);
    assert!(runtime_dir(&dir.path().join("missing/day.sqlite")).is_err());
    assert_eq!(outbox_dir(&db), dir.path().join("day.sqlite.outbox"));
    Ok(())
}
