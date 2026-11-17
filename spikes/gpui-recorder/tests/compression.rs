use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use team_up_gpui_spike::{
    Store,
    activity::ActivityPayload,
    reader::{Reader, Scope},
};

fn payload(i: usize) -> Value {
    json!({"event_id":format!("event-{i}"),"time":1794350000000_i64+i as i64,
        "application":"Browser","action":"accessibility","window":"Document","target":format!("Control {i}"),
        "url":"https://example.org/a?x=1", "metadata":{"event":{"notification":"AXValueChanged"},
        "attributes":{"AXValue":"Repeated window and element state 🐝\n".repeat(150),"counter":i}},
        "unknown_os_field":{"bytes":[0,1,255],"special":"|\\\n\t\""}})
}
fn all() -> Scope {
    Scope {
        from: 0,
        to: i64::MAX,
        kinds: vec!["activity".into()],
        after: None,
    }
}

#[test]
fn legacy_rows_migrate_losslessly_without_cursor_changes_and_reopen_idempotently() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.sqlite");
    // A pre-compression schema; sqlite3def must add the new columns and dictionary table.
    let db = Connection::open(&path)?;
    db.execute_batch(r#"CREATE TABLE activity_events("id" INTEGER PRIMARY KEY,"event_id" TEXT NOT NULL UNIQUE,"time" INTEGER NOT NULL,"application" TEXT NOT NULL,"action" TEXT NOT NULL,"payload" TEXT NOT NULL);"#)?;
    for i in 0..300 {
        let v = payload(i);
        db.execute("INSERT INTO activity_events(event_id,time,application,action,payload) VALUES(?1,?2,'Browser','accessibility',?3)",params![v["event_id"].as_str(),v["time"].as_i64(),v.to_string()])?;
    }
    drop(db);
    let store = Store::open(&path)?;
    let reader = Reader::open(&path)?;
    let first = reader.snapshot(all(), 2000)?;
    assert_eq!(first.events.len(), 300);
    let db = Connection::open(&path)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM activity_compression_dictionaries",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    let sizes: (i64, i64) = db.query_row(
        "SELECT sum(payload_bytes),sum(length(payload_zstd)) FROM activity_events",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(sizes.1 < sizes.0 / 3);
    for i in 0..300 {
        let id = format!("event-{i}");
        assert_eq!(reader.activity(&id)?["payload"], payload(i));
        let (compressed,size,dictionary):(Vec<u8>,i64,Vec<u8>)=db.query_row("SELECT a.payload_zstd,a.payload_bytes,d.dictionary FROM activity_events a JOIN activity_compression_dictionaries d ON a.dictionary_id=d.id WHERE event_id=?1",[&id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!(
            zstd::bulk::Decompressor::with_dictionary(&dictionary)?
                .decompress(&compressed, size as usize)?,
            payload(i).to_string().as_bytes()
        );
    }
    drop(store);
    let store = Store::open(&path)?;
    assert!(reader.next(&first.next_cursor, 2000)?.events.is_empty());
    // New writes use the persisted dictionary and survive another restart.
    store.ingest_activity(serde_json::from_value(payload(301))?)?;
    let next = reader.next(&first.next_cursor, 2000)?;
    assert_eq!(next.events.len(), 1);
    drop(store);
    drop(Store::open(&path)?);
    assert_eq!(
        reader.activity("event-301")?["payload"],
        serde_json::to_value(serde_json::from_value::<ActivityPayload>(payload(301))?)?
    );
    Ok(())
}

#[test]
fn new_database_trains_after_warmup_and_keeps_plain_zstd_rows_readable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("new.sqlite");
    let store = Store::open(&path)?;
    for i in 0..300 {
        store.ingest_activity(serde_json::from_value::<ActivityPayload>(payload(i))?)?;
    }
    let db = Connection::open(&path)?;
    let (plain, dict): (i64, i64) = db.query_row(
        "SELECT sum(dictionary_id IS NULL),sum(dictionary_id IS NOT NULL) FROM activity_events",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(
        plain > 0 && dict > 0,
        "Warmup and dictionary frames must coexist"
    );
    let reader = Reader::open(&path)?;
    assert_eq!(
        reader.activity("event-0")?["payload"],
        serde_json::to_value(serde_json::from_value::<ActivityPayload>(payload(0))?)?
    );
    assert_eq!(
        reader.activity("event-299")?["payload"]["metadata"],
        payload(299)["metadata"]
    );
    let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 10).unwrap();
    assert_eq!(store.activity_for_day(day)?.len(), 300);
    assert!(
        store
            .ingest_activity(serde_json::from_value(payload(299))?)?
            .is_none()
    );
    Ok(())
}

#[test]
fn legacy_writer_and_corrupt_frames_do_not_silently_return_incomplete_payloads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mixed.sqlite");
    let store = Store::open(&path)?;
    store.ingest_activity(serde_json::from_value(payload(0))?)?;
    let reader = Reader::open(&path)?;
    let before = reader.snapshot(all(), 2000)?;
    let db = Connection::open(&path)?;
    let mut replacement = payload(0);
    replacement["target"] = json!("Updated target");
    db.execute(
        "UPDATE activity_events SET payload=?1 WHERE event_id='event-0'",
        [replacement.to_string()],
    )?;
    assert_eq!(reader.activity("event-0")?["payload"], replacement);
    let after = reader.next(&before.next_cursor, 2000)?;
    assert_eq!(after.events.len(), 1);
    assert_eq!(after.events[0]["text"], "Updated target");
    drop(store);
    drop(Store::open(&path)?);
    assert!(
        reader.next(&after.next_cursor, 2000)?.events.is_empty(),
        "Compression is not a logical activity change"
    );
    replacement["metadata"]["new_os_attribute"] = json!("Changed without changing the summary");
    db.execute(
        "UPDATE activity_events SET payload=?1 WHERE event_id='event-0'",
        [replacement.to_string()],
    )?;
    assert_eq!(reader.activity("event-0")?["payload"], replacement);
    assert_eq!(
        reader.next(&after.next_cursor, 2000)?.events.len(),
        1,
        "Raw-only changes must be visible to cursor clients"
    );
    drop(Store::open(&path)?);
    db.execute(
        "UPDATE activity_events SET payload_zstd=x'010203' WHERE event_id='event-0'",
        [],
    )?;
    assert!(
        reader.activity("event-0").is_err(),
        "Never fall back to the incomplete summary on corruption"
    );
    Ok(())
}

#[test]
fn existing_reader_trigger_is_updated_without_replaying_historical_activity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("existing-reader.sqlite");
    drop(Store::open(&path)?);
    let db = Connection::open(&path)?;
    let original = payload(0);
    db.execute("INSERT INTO activity_events(event_id,time,application,action,payload) VALUES('event-0',1794350000000,'Browser','accessibility',?1)", [original.to_string()])?;
    let sql: String = db.query_row(
        "SELECT sql FROM sqlite_master WHERE name='reader_activity_events_update'",
        [],
        |r| r.get(0),
    )?;
    let start = sql.find("\nWHEN").unwrap();
    let end = sql.find("\nBEGIN").unwrap();
    let old = format!(
        "{}\nWHEN OLD.\"payload\" <> NEW.\"payload\"{}",
        &sql[..start],
        &sql[end..]
    );
    db.execute_batch("DROP TRIGGER reader_activity_events_update;")?;
    db.execute_batch(&old)?;
    let reader = Reader::open(&path)?;
    let before = reader.snapshot(all(), 2000)?;
    drop(Store::open(&path)?);
    assert!(reader.next(&before.next_cursor, 2000)?.events.is_empty());
    assert_eq!(reader.activity("event-0")?["payload"], original);
    Ok(())
}
