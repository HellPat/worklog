use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::Value;
use team_up_gpui_spike::{
    Store,
    activity::ActivityPayload,
    context::{Manager, Request},
};
struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    manager: Manager,
}
fn fixture() -> Result<Fixture> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("context.sqlite");
    let store = Store::open(&path)?;
    let db = Connection::open(&path)?;
    for (time, text) in [
        (500, "before"),
        (1500, "first"),
        (2500, "paused"),
        (4500, "resumed"),
        (6500, "later"),
    ] {
        db.execute(
            "INSERT INTO utterances(time,speaker,text) VALUES(?1,'Me',?2)",
            params![time, text],
        )?;
        store.ingest_activity(ActivityPayload {
            event_id: format!("event-{time}"),
            time,
            application: "Chrome".into(),
            action: "navigation".into(),
            window: text.into(),
            ..Default::default()
        })?;
    }
    let manager = Manager::open(&path)?;
    Ok(Fixture {
        _dir: dir,
        path,
        manager,
    })
}
fn texts(v: &Value) -> Vec<String> {
    v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["text"].as_str().unwrap_or("").to_owned())
        .collect()
}
#[test]
fn pause_resume_excludes_gap_finish_stays_readable_without_expiry_and_delete_keeps_recordings()
-> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    let s = m.create(1000, None, 5000)?;
    m.stop(&s.id, 2000)?;
    m.restart(&s.id, 4000)?;
    m.restart(&s.id, 4001)?;
    assert_eq!(
        m.get(&s.id)?.intervals,
        vec![(1000, Some(2000)), (4000, None)]
    );
    assert_eq!(
        texts(&m.read(&s.id, &Request::default(), 5000)?),
        ["first", "resumed"]
    );
    assert_eq!(m.get(&s.id)?.last_used_at, Some(5000));
    m.finish(&s.id, 5000)?;
    m.finish(&s.id, 6000)?;
    assert_eq!(m.get(&s.id)?.status(100_000_000), "Finished");
    assert!(m.restart(&s.id, 6000).is_err());
    assert_eq!(
        texts(&m.read(&s.id, &Request::default(), 100_000_000)?),
        ["first", "resumed"]
    );
    m.delete(&s.id, 100_000_001)?;
    let reopened = Manager::open(&f.path)?;
    assert!(reopened.list()?.is_empty());
    assert!(reopened.get(&s.id).is_err());
    assert!(
        reopened
            .read(&s.id, &Request::default(), 100_000_002)
            .is_err()
    );
    assert!(reopened.restart(&s.id, 100_000_002).is_err());
    assert_eq!(
        Connection::open(&f.path)?.query_row("SELECT count(*) FROM utterances", [], |r| r
            .get::<_, i64>(0))?,
        5
    );
    drop(Store::open(&f.path)?);
    assert!(reopened.list()?.is_empty());
    Ok(())
}
#[test]
fn ids_are_plain_references_no_secret_server_or_credentials() -> Result<()> {
    let f = fixture()?;
    let s = f.manager.create(1000, Some(2000), 5000)?;
    let p = f.manager.prompt(&s.id)?;
    assert!(p.contains(&format!("--session '{}'", s.id)));
    assert!(p.contains("--database"));
    assert!(p.contains("--wait 30"));
    assert!(p.contains("1970-01-01T00:00:01+00:00 → 1970-01-01T00:00:02+00:00"));
    for old in ["--api-key", "--server", "Bearer", "JWT"] {
        assert!(!p.contains(old));
    }
    assert!(!f.path.with_extension("access-secret").exists());
    assert!(!f.path.with_extension("api.json").exists());
    assert_eq!(
        texts(&f.manager.read(&s.id, &Request::default(), 50_000_000)?),
        ["first"]
    );
    Ok(())
}
#[test]
fn scopes_raw_activity_and_cursor_session_identity_are_checked_each_read() -> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    let s = m.create(1000, Some(2000), 5000)?;
    let page = m.read(&s.id, &Request::default(), 5000)?;
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    let another = m.create(0, None, 5000)?;
    assert!(
        m.read(
            &another.id,
            &Request {
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
            5001
        )
        .is_err()
    );
    for cursor in ["wa1.obsolete", "wc1.bad", "wc1.8J-QnQ", "wl1.owner"] {
        assert!(
            m.read(
                &s.id,
                &Request {
                    cursor: Some(cursor.into()),
                    ..Default::default()
                },
                5001
            )
            .is_err()
        );
    }
    let activity = |id: &str| Request {
        activity: Some(format!("activity:event-{id}")),
        ..Default::default()
    };
    assert!(m.read(&s.id, &activity("1500"), 5000).is_err());
    m.permissions(&s.id, true, true)?;
    assert!(m.read(&s.id, &activity("1500"), 5000).is_ok());
    for id in ["500", "2500", "6500", "missing"] {
        assert!(m.read(&s.id, &activity(id), 5000).is_err());
    }
    m.permissions(&s.id, false, false)?;
    assert!(m.read(&s.id, &Request::default(), 6000).is_err());
    assert_eq!(m.get(&s.id)?.last_used_at, Some(5000));
    m.permissions(&s.id, false, true)?;
    let page = m.read(&s.id, &Request::default(), 6001)?;
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert_eq!(page["events"][0]["kind"], "activity");
    assert!(
        m.read(
            &s.id,
            &Request {
                activity: Some("x".into()),
                cursor: Some(cursor),
                ..Default::default()
            },
            6002
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn small_batches_pagination_late_speech_and_deletes_are_resumable() -> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    let s = m.create(1000, Some(5000), 5000)?;
    let mut request = Request {
        limit: 1,
        ..Default::default()
    };
    let mut got = vec![];
    loop {
        let page = m.read(&s.id, &request, 7000)?;
        got.extend(texts(&page));
        request.cursor = page["next_cursor"].as_str().map(str::to_owned);
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(got, ["first", "paused", "resumed"]);
    let db = Connection::open(&f.path)?;
    db.execute(
        "INSERT INTO utterances(time,speaker,text) VALUES(1800,'Me','late final')",
        [],
    )?;
    let page = m.read(&s.id, &request, 8000)?;
    assert_eq!(texts(&page), ["late final"]);
    request.cursor = page["next_cursor"].as_str().map(str::to_owned);
    db.execute("DELETE FROM utterances WHERE text='late final'", [])?;
    let page = m.read(&s.id, &request, 9000)?;
    assert_eq!(page["events"][0]["operation"], "delete");
    let replay = m.read(&s.id, &request, 9000)?;
    assert_eq!(page, replay);
    let empty = m.read(
        &s.id,
        &Request {
            cursor: page["next_cursor"].as_str().map(str::to_owned),
            ..Default::default()
        },
        9000,
    )?;
    assert!(texts(&empty).is_empty());
    Ok(())
}
#[test]
fn crossing_boundary_speech_is_excluded_even_when_finalized_late() -> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    let s = m.create(7000, None, 8000)?;
    let page = m.read(&s.id, &Request::default(), 8000)?;
    m.stop(&s.id, 9000)?;
    let store = Store::open(&f.path)?;
    for (start, end, text) in [(8500, 9500, "crosses pause"), (8000, 8900, "inside range")] {
        store.ingest_segment(&team_up_gpui_spike::model::Segment {
            id: uuid::Uuid::new_v4(),
            source: "microphone".into(),
            start: chrono::DateTime::from_timestamp_millis(start).unwrap(),
            end: chrono::DateTime::from_timestamp_millis(end).unwrap(),
            text: text.into(),
        })?;
    }
    let next = m.read(
        &s.id,
        &Request {
            cursor: page["next_cursor"].as_str().map(str::to_owned),
            ..Default::default()
        },
        10000,
    )?;
    assert_eq!(texts(&next), ["inside range"]);
    Ok(())
}
#[test]
fn validation_limits_names_and_lifecycle_errors_do_not_create_surprise_data() -> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    for (from, to) in [(6000, None), (1000, Some(1000)), (1000, Some(6000))] {
        assert!(m.create(from, to, 5000).is_err());
    }
    let s = m.create(1000, Some(2000), 5000)?;
    assert!(m.restart(&s.id, 1999).is_err());
    m.rename(&s.id, "  Daily review  ")?;
    assert_eq!(m.get(&s.id)?.name, "Daily review");
    for name in [" ".to_string(), "x".repeat(201)] {
        assert!(m.rename(&s.id, &name).is_err());
    }
    for limit in [0, 201, usize::MAX] {
        assert!(
            m.read(
                &s.id,
                &Request {
                    limit,
                    ..Default::default()
                },
                5000
            )
            .is_err()
        );
    }
    assert_eq!(Request::default().limit, 50);
    for op in [
        m.stop("missing", 5000),
        m.finish("missing", 5000),
        m.delete("missing", 5000),
        m.permissions("missing", true, true),
        m.rename("missing", "name"),
    ] {
        assert!(op.is_err());
    }
    let missing = f.path.with_file_name("missing.sqlite");
    assert!(Manager::open(&missing).is_err());
    assert!(!missing.exists());
    Ok(())
}
#[test]
fn legacy_ranges_migrate_once_without_reviving_revoked_or_deleted_sessions() -> Result<()> {
    let f = fixture()?;
    let db = Connection::open(&f.path)?;
    db.execute("DELETE FROM context_migrations", [])?;
    for (id, closed, expiry) in [
        ("live", None, 9_000_000_000_000i64),
        ("expired", None, 6000),
        ("revoked", Some(7000), 9000),
    ] {
        db.execute("INSERT INTO access_ranges(id,nonce,created_at,expires_at,closed_at,transcript,activity,last_used_at) VALUES(?1,'old-token',1000,?2,?3,1,1,3000)",params![id,expiry,closed])?;
        db.execute("INSERT INTO access_intervals(range_id,start,\"end\") VALUES(?1,1000,2000),(?1,4000,NULL)",[id])?;
    }
    drop(Store::open(&f.path)?);
    let m = Manager::open(&f.path)?;
    assert_eq!(
        m.get("live")?.intervals,
        vec![(1000, Some(2000)), (4000, None)]
    );
    assert_eq!(
        m.get("expired")?.intervals,
        vec![(1000, Some(2000)), (4000, Some(6000))]
    );
    assert!(m.get("revoked").is_err());
    assert_eq!(m.get("expired")?.last_used_at, Some(3000));
    assert_eq!(
        texts(&m.read("expired", &Request::default(), 50_000_000)?).len(),
        4
    ); // two speech + two activity
    m.delete("live", 8000)?;
    drop(Store::open(&f.path)?);
    assert!(m.get("live").is_err());
    assert_eq!(m.list()?.len(), 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM access_ranges", [], |r| r
            .get::<_, i64>(0))?,
        3
    );
    Ok(())
}
#[test]
fn copied_prompt_quotes_paths_and_needs_no_app_process() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a 'quoted' context.sqlite");
    drop(Store::open(&path)?);
    let m = Manager::open(&path)?;
    let s = m.create(0, Some(1000), 2000)?;
    let p = m.prompt(&s.id)?;
    assert!(p.contains("'\\''quoted'\\''"));
    assert!(p.contains("GUI need not be running"));
    Ok(())
}

#[test]
fn storage_failures_roll_back_finish_delete_resume_and_last_read() -> Result<()> {
    let f = fixture()?;
    let m = &f.manager;
    let s = m.create(1000, None, 5000)?;
    let db = Connection::open(&f.path)?;
    db.execute_batch("CREATE TRIGGER deny_context_change BEFORE UPDATE ON context_sessions BEGIN SELECT RAISE(ABORT,'canned storage failure'); END;")?;
    assert!(m.finish(&s.id, 6000).is_err());
    assert!(m.get(&s.id)?.running(6000));
    assert!(m.delete(&s.id, 6000).is_err());
    assert!(m.get(&s.id)?.running(6000));
    assert!(m.permissions(&s.id, false, true).is_err());
    assert!(m.get(&s.id)?.transcript);
    assert!(!m.get(&s.id)?.activity);
    assert!(m.rename(&s.id, "Changed").is_err());
    assert_ne!(m.get(&s.id)?.name, "Changed");
    assert!(m.read(&s.id, &Request::default(), 6000).is_err());
    assert!(m.get(&s.id)?.last_used_at.is_none());
    db.execute_batch("DROP TRIGGER deny_context_change")?;
    m.stop(&s.id, 6000)?;
    db.execute_batch("CREATE TRIGGER deny_context_resume BEFORE INSERT ON context_intervals BEGIN SELECT RAISE(ABORT,'canned resume failure'); END;")?;
    assert!(m.restart(&s.id, 7000).is_err());
    assert_eq!(m.get(&s.id)?.intervals, vec![(1000, Some(6000))]);
    db.execute_batch("DROP TRIGGER deny_context_resume")?;
    m.restart(&s.id, 7000)?;
    assert!(m.get(&s.id)?.running(7000));
    Ok(())
}

#[test]
fn copied_prompt_is_one_small_starting_command_with_explicit_sources() -> Result<()> {
    let f = fixture()?;
    let s = f.manager.create(1000, Some(2000), 5000)?;
    let prompt = f.manager.prompt(&s.id)?;
    assert_eq!(
        prompt
            .lines()
            .filter(|line| line.contains("--database"))
            .count(),
        1
    );
    assert!(prompt.split_whitespace().count() < 260);
    assert!(prompt.contains("Transcript: included; computer activity: excluded"));
    assert!(prompt.contains("--resume CURSOR") && prompt.contains("has_more"));
    f.manager.permissions(&s.id, false, true)?;
    let prompt = f.manager.prompt(&s.id)?;
    assert!(prompt.contains("Transcript: excluded; computer activity: included"));
    Ok(())
}
