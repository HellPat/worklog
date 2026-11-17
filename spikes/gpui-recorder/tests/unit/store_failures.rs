use super::*;

fn saved() -> Result<(tempfile::TempDir, Store)> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(&directory.path().join("storage.sqlite"))?;
    Ok((directory, store))
}

#[test]
fn a_corrupt_reader_initialization_flag_preserves_identity_and_data_until_repaired() -> Result<()> {
    let (_directory, store) = saved()?;
    store.add_timeline_entry(1000, "Preserved note", false)?;
    let identity: String = store.connection.query_row(
        "SELECT database_id FROM reader_state WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    let cursor = store.change_cursor()?;
    store
        .connection
        .execute("UPDATE reader_state SET initialized='damaged'", [])?;
    let error = store.initialize_reader().unwrap_err();
    assert!(matches!(
        error.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::InvalidColumnType(..))
    ));
    let unchanged: (String, String) = store.connection.query_row(
        "SELECT database_id,initialized FROM reader_state WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(unchanged, (identity.clone(), "damaged".into()));
    assert_eq!(store.change_cursor()?, cursor);
    assert_eq!(store.timeline_entries()?[0].body, "Preserved note");
    store
        .connection
        .execute("UPDATE reader_state SET initialized=1", [])?;
    store.initialize_reader()?;
    let after: String = store.connection.query_row(
        "SELECT database_id FROM reader_state WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(after, identity);
    assert_eq!(store.change_cursor()?, cursor);
    Ok(())
}

#[test]
fn missing_activity_details_are_an_error_and_do_not_change_existing_events() -> Result<()> {
    let (_directory, store) = saved()?;
    store.ingest_activity(crate::activity::ActivityPayload {
        event_id: "preserved-activity".into(),
        application: "Chrome".into(),
        action: "navigation".into(),
        time: 1000,
        ..Default::default()
    })?;
    let cursor = store.change_cursor()?;
    let error = store.display_activity("missing-activity").unwrap_err();
    assert!(matches!(
        error.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::QueryReturnedNoRows)
    ));
    let kept = store.display_activity("preserved-activity")?;
    assert_eq!(kept.event.event_id, "preserved-activity");
    assert_eq!(kept.event.application, "Chrome");
    assert_eq!(store.change_cursor()?, cursor);
    Ok(())
}

#[test]
fn seed_write_failure_rolls_back_earlier_rows_and_change_feed_before_retry() -> Result<()> {
    let (_directory, mut store) = saved()?;
    let cursor = store.change_cursor()?;
    store.connection.execute_batch("CREATE TEMP TRIGGER reject_second BEFORE INSERT ON utterances WHEN new.id=1 BEGIN SELECT RAISE(ABORT,'canned seed rejection'); END;")?;
    assert!(
        store
            .seed()
            .unwrap_err()
            .to_string()
            .contains("canned seed rejection")
    );
    assert!(store.utterances()?.is_empty());
    assert_eq!(store.change_cursor()?, cursor);
    store
        .connection
        .execute_batch("DROP TRIGGER reject_second")?;
    store.seed()?;
    assert!(!store.utterances()?.is_empty());
    Ok(())
}

#[test]
fn legacy_range_linking_rolls_back_endpoints_and_can_retry_after_each_write_failure() -> Result<()>
{
    let (_directory, store) = saved()?;
    store.connection.execute(
        "INSERT INTO notes(start,end,label,body) VALUES(1000,2000,'Legacy span','Keep this')",
        [],
    )?;
    for (name, condition) in [
        (
            "reject_end",
            "BEFORE INSERT ON timeline_entries WHEN new.time=2000",
        ),
        ("reject_link", "BEFORE INSERT ON span_breakpoints"),
    ] {
        let cursor = store.change_cursor()?;
        store.connection.execute_batch(&format!("CREATE TEMP TRIGGER {name} {condition} BEGIN SELECT RAISE(ABORT,'canned range rejection'); END;"))?;
        assert!(
            store
                .link_legacy_spans()
                .unwrap_err()
                .to_string()
                .contains("canned range rejection")
        );
        assert!(store.timeline_entries()?.is_empty());
        assert_eq!(
            store
                .connection
                .query_row("SELECT count(*) FROM span_breakpoints", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        assert_eq!(store.change_cursor()?, cursor);
        store
            .connection
            .execute_batch(&format!("DROP TRIGGER {name}"))?;
    }
    store.link_legacy_spans()?;
    assert_eq!(store.timeline_entries()?.len(), 2);
    assert_eq!(store.notes()?[0].body, "Keep this");
    store.link_legacy_spans()?;
    assert_eq!(store.timeline_entries()?.len(), 2);
    Ok(())
}

#[test]
fn rejected_comments_and_legacy_label_updates_leave_saved_content_and_feed_unchanged() -> Result<()>
{
    let (_directory, store) = saved()?;
    let id = store.add_timeline_entry(1000, "Preserved comment", true)?;
    store.update_breakpoint_label(id, "Preserved label")?;
    let cursor = store.change_cursor()?;
    store.connection.execute_batch("CREATE TEMP TRIGGER reject_entry BEFORE INSERT ON timeline_entries BEGIN SELECT RAISE(ABORT,'canned entry rejection'); END; CREATE TEMP TRIGGER reject_label BEFORE UPDATE ON timeline_entries BEGIN SELECT RAISE(ABORT,'canned label rejection'); END;")?;
    assert!(
        store
            .add_timeline_entry(2000, "Uncommitted comment", false)
            .unwrap_err()
            .to_string()
            .contains("canned entry rejection")
    );
    assert!(
        store
            .update_breakpoint_label(id, "Uncommitted label")
            .unwrap_err()
            .to_string()
            .contains("canned label rejection")
    );
    let entries = store.timeline_entries()?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].body, "Preserved comment");
    assert_eq!(entries[0].label, "Preserved label");
    assert_eq!(store.change_cursor()?, cursor);
    Ok(())
}

#[test]
fn malformed_stored_reply_and_cursor_types_return_errors_instead_of_partial_results() -> Result<()>
{
    let (_directory, store) = saved()?;
    store.connection.execute(
        "INSERT INTO utterances(id,time,speaker,text) VALUES(1,1000,'Me','Words')",
        [],
    )?;
    store.reply(1, "A valid reply")?;
    store
        .connection
        .execute_batch("DROP TRIGGER reader_replies_insert")?;
    store
        .connection
        .execute("INSERT INTO replies(utterance,body) VALUES(1,x'ff')", [])?;
    assert!(store.all_replies().is_err());
    store.connection.execute_batch("DROP TABLE reader_changes; CREATE TABLE reader_changes(seq TEXT); INSERT INTO reader_changes VALUES('not a cursor')")?;
    assert!(store.change_cursor().is_err());
    Ok(())
}

#[test]
fn schema_foreign_key_failure_rolls_back_the_planned_schema_change() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("orphan.sqlite");
    let database = Connection::open(&path)?;
    let original = "CREATE TABLE parents(id INTEGER PRIMARY KEY); CREATE TABLE children(id INTEGER PRIMARY KEY,parent_id INTEGER REFERENCES parents(id));";
    database.execute_batch("PRAGMA foreign_keys=OFF")?;
    database.execute_batch(original)?;
    database.execute("INSERT INTO children VALUES(1,99)", [])?;
    let desired = format!("{original} CREATE TABLE newly_planned(id INTEGER PRIMARY KEY);");
    let error = reconcile_schema(&path, &desired).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Schema change violates foreign keys"),
        "{error:#}"
    );
    assert_eq!(
        database.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='newly_planned'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(
        database.query_row("SELECT parent_id FROM children WHERE id=1", [], |r| r
            .get::<_, i64>(0))?,
        99
    );
    Ok(())
}

#[test]
fn headless_activity_reads_keep_precompression_payloads_lossless_without_upgrading_the_database()
-> Result<()> {
    let database = Connection::open_in_memory()?;
    database.execute_batch(
        "CREATE TABLE activity_events(event_id TEXT PRIMARY KEY,payload TEXT NOT NULL)",
    )?;
    let payload=serde_json::json!({"event_id":"old-event","unknown":{"text":"original 🐝","children":[1,2,3]}}).to_string();
    database.execute(
        "INSERT INTO activity_events VALUES('old-event',?1)",
        [&payload],
    )?;
    assert_eq!(activity_compression::load(&database, "old-event")?, payload);
    assert!(activity_compression::load(&database, "missing").is_err());
    assert_eq!(
        database.query_row(
            "SELECT count(*) FROM pragma_table_info('activity_events')",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        2
    );
    Ok(())
}

#[test]
fn connected_ranges_normalize_reversed_endpoints_and_reject_missing_or_comment_endpoints()
-> Result<()> {
    let (_directory, store) = saved()?;
    let start = store.add_timeline_entry(1000, "Start", true)?;
    let end = store.add_timeline_entry(2000, "End", true)?;
    let comment = store.add_timeline_entry(1500, "Comment", false)?;
    let note = Note {
        span: Span {
            from: 1000,
            to: 2000,
        },
        label: "Retained range".into(),
        body: "Content".into(),
    };
    for (a, b) in [(comment, end), (start, comment), (-1, end), (start, -1)] {
        assert!(store.save_connected_span(&note, a, b).is_err());
        assert!(store.notes()?.is_empty());
    }
    store.save_connected_span(&note, end, start)?;
    assert_eq!(store.notes()?, [note]);
    let endpoints =
        store
            .connection
            .query_row("SELECT start_id,end_id FROM span_breakpoints", [], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?;
    assert_eq!(endpoints, (start, end));
    assert_eq!(store.timeline_entries()?.len(), 3);
    Ok(())
}

#[test]
fn reader_initialization_preserves_identity_and_retries_a_failed_backfill_atomically() -> Result<()>
{
    let (_directory, store) = saved()?;
    let identity: String =
        store
            .connection
            .query_row("SELECT database_id FROM reader_state WHERE id=1", [], |r| {
                r.get(0)
            })?;
    store.initialize_reader()?;
    let same: String =
        store
            .connection
            .query_row("SELECT database_id FROM reader_state WHERE id=1", [], |r| {
                r.get(0)
            })?;
    assert_eq!(same, identity);
    store.connection.execute_batch("UPDATE reader_state SET initialized=0; CREATE TEMP TRIGGER reject_initialization BEFORE UPDATE ON reader_state BEGIN SELECT RAISE(ABORT,'canned initialization rejection'); END;")?;
    assert!(
        store
            .initialize_reader()
            .unwrap_err()
            .to_string()
            .contains("canned initialization rejection")
    );
    let initialized: bool =
        store
            .connection
            .query_row("SELECT initialized FROM reader_state WHERE id=1", [], |r| {
                r.get(0)
            })?;
    assert!(!initialized);
    store
        .connection
        .execute_batch("DROP TRIGGER reject_initialization")?;
    store.initialize_reader()?;
    let initialized: bool =
        store
            .connection
            .query_row("SELECT initialized FROM reader_state WHERE id=1", [], |r| {
                r.get(0)
            })?;
    assert!(initialized);
    Ok(())
}
