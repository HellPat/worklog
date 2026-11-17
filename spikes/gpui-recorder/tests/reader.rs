use anyhow::Result;
use serde_json::{Value, json};
use team_up_gpui_spike::{
    Store,
    model::Segment,
    reader::{KINDS, Reader, Scope},
};
fn scope() -> Scope {
    Scope {
        from: 0,
        to: 100_000,
        kinds: KINDS.iter().map(|s| s.to_string()).collect(),
        after: None,
    }
}

#[test]
fn unreadable_databases_and_out_of_range_stored_dates_fail_without_initializing_or_panicking()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let absent = dir.path().join("absent.sqlite");
    assert!(Reader::open(&absent).is_err());
    assert!(!absent.exists());
    let blank = dir.path().join("blank.sqlite");
    std::fs::write(&blank, [])?;
    assert!(Reader::open(&blank).is_err());
    assert_eq!(std::fs::metadata(&blank)?.len(), 0);
    let path = dir.path().join("invalid-date.sqlite");
    let store = Store::open(&path)?;
    store.add_timeline_entry(i64::MAX - 1, "Corrupt imported date", false)?;
    let reader = Reader::open(&path)?;
    assert!(
        reader
            .days(1)
            .unwrap_err()
            .to_string()
            .contains("Stored date is out of range")
    );
    assert!(
        reader
            .snapshot(
                Scope {
                    from: 0,
                    to: i64::MAX,
                    kinds: vec!["note".into()],
                    after: None
                },
                1
            )
            .unwrap_err()
            .to_string()
            .contains("Stored timestamp is out of range")
    );
    Ok(())
}
fn segment(time: i64, text: &str) -> Segment {
    Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: chrono::DateTime::from_timestamp_millis(time).unwrap(),
        end: chrono::DateTime::from_timestamp_millis(time + 100).unwrap(),
        text: text.into(),
    }
}
fn event_id(value: &Value) -> &str {
    value["id"].as_str().unwrap()
}
#[test]
fn a_corrupt_feed_row_rejects_the_entire_page_and_the_same_cursor_recovers_after_repair()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("damaged-feed.sqlite");
    let store = Store::open(&path)?;
    let reader = Reader::open(&path)?;
    let before = reader.snapshot(scope(), 200)?.next_cursor;
    store.ingest_segment(&segment(1000, "First complete message"))?;
    store.ingest_segment(&segment(2000, "Second complete message"))?;
    let database = rusqlite::Connection::open(&path)?;
    let sequence: i64 =
        database.query_row("SELECT MAX(seq) FROM reader_changes", [], |row| row.get(0))?;
    let original: String = database.query_row(
        "SELECT payload FROM reader_changes WHERE seq=?1",
        [sequence],
        |row| row.get(0),
    )?;
    database.execute(
        "UPDATE reader_changes SET payload=x'ff' WHERE seq=?1",
        [sequence],
    )?;
    for result in [reader.snapshot(scope(), 200), reader.next(&before, 200)] {
        let error = result.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<rusqlite::Error>(),
                Some(rusqlite::Error::InvalidColumnType(..))
            ),
            "{error:#}"
        );
    }
    database.execute(
        "UPDATE reader_changes SET payload=?1 WHERE seq=?2",
        rusqlite::params![original, sequence],
    )?;
    let snapshot = reader.snapshot(scope(), 200)?;
    let resumed = reader.next(&before, 200)?;
    for page in [snapshot, resumed] {
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.events[0]["text"], "First complete message");
        assert_eq!(page.events[1]["text"], "Second complete message");
        assert!(reader.next(&page.next_cursor, 200)?.events.is_empty());
    }
    let after: i64 =
        database.query_row("SELECT MAX(seq) FROM reader_changes", [], |row| row.get(0))?;
    assert_eq!(
        after, sequence,
        "Reading a damaged feed must not write events"
    );
    Ok(())
}
#[test]
fn cursor_catches_late_speech_edits_deletions_and_is_read_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("reader.sqlite");
    let store = Store::open(&path)?;
    store.ingest_segment(&segment(10_000, "First final utterance"))?;
    let breakpoint = store.add_timeline_entry(20_000, "", true)?;
    let reader = Reader::open(&path)?;
    let first = reader.snapshot(scope(), 200)?;
    assert_eq!(first.events.len(), 2);
    assert!(reader.next(&first.next_cursor, 200)?.events.is_empty());
    // This finishes later, but starts before everything already read.
    let late = store
        .ingest_segment(&segment(500, "Late recognition"))?
        .unwrap();
    store.update_breakpoint_label(breakpoint, "Changed | label\nUnicode 🐝")?;
    let next = reader.next(&first.next_cursor, 200)?;
    assert_eq!(
        next.events.len(),
        2,
        "Text and metadata in one commit should be coalesced"
    );
    assert!(
        next.events
            .iter()
            .any(|e| event_id(e) == format!("message:{}", late.id))
    );
    assert!(
        next.events
            .iter()
            .any(|e| e["label"] == "Changed | label\nUnicode 🐝")
    );
    store.update_breakpoint_label(breakpoint, "Changed | label\nUnicode 🐝")?;
    assert!(
        reader.next(&next.next_cursor, 200)?.events.is_empty(),
        "Saving an unchanged label produced a spurious update"
    );
    let db = rusqlite::Connection::open(&path)?;
    db.execute("DELETE FROM timeline_entries WHERE id=?1", [breakpoint])?;
    let deletion = reader.next(&next.next_cursor, 200)?;
    assert_eq!(deletion.events.len(), 1);
    assert_eq!(deletion.events[0]["operation"], "delete");
    let before: i64 = db.query_row("SELECT MAX(seq) FROM reader_changes", [], |r| r.get(0))?;
    assert!(reader.next(&deletion.next_cursor, 200)?.events.is_empty());
    let after: i64 = db.query_row("SELECT MAX(seq) FROM reader_changes", [], |r| r.get(0))?;
    assert_eq!(
        before, after,
        "Reader queries must not create their own activity events"
    );
    Ok(())
}
#[test]
fn snapshot_pages_are_frozen_and_cursor_resumes_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("paging.sqlite");
    let store = Store::open(&path)?;
    for time in [1000, 2000, 3000] {
        store.ingest_segment(&segment(time, &format!("Speech {time}")))?;
    }
    let reader = Reader::open(&path)?;
    let first = reader.snapshot(scope(), 1)?;
    assert!(first.has_more);
    let changed = first.events[0]["id"].as_str().unwrap().to_owned();
    let db = rusqlite::Connection::open(&path)?;
    db.execute(
        "UPDATE utterances SET text='Edited while paginating' WHERE id=2",
        [],
    )?;
    let new = store
        .ingest_segment(&segment(1500, "Arrived during pagination"))?
        .unwrap();
    let second = reader.next(&first.next_cursor, 1)?;
    assert_eq!(
        second.events[0]["text"], "Speech 2000",
        "Snapshot changed between pages"
    );
    let third = reader.next(&second.next_cursor, 1)?;
    assert!(!third.has_more);
    assert_eq!(third.events[0]["text"], "Speech 3000");
    drop(reader);
    drop(store);
    let reader = Reader::open(&path)?;
    let updates = reader.next(&third.next_cursor, 200)?;
    assert_eq!(updates.events.len(), 2);
    assert!(
        updates
            .events
            .iter()
            .any(|e| e["text"] == "Edited while paginating")
    );
    assert!(
        updates
            .events
            .iter()
            .any(|e| event_id(e) == format!("message:{}", new.id))
    );
    assert!(!updates.events.iter().any(|e| event_id(e) == changed));
    Ok(())
}
#[test]
fn filters_track_entries_moving_out_of_range_and_message_anchors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("filters.sqlite");
    let store = Store::open(&path)?;
    let anchor = store.ingest_segment(&segment(2000, "Anchor"))?.unwrap();
    store.ingest_segment(&segment(1000, "Before"))?;
    store.ingest_segment(&segment(3000, "After"))?;
    let breakpoint = store.add_timeline_entry(3500, "", true)?;
    let reader = Reader::open(&path)?;
    let mut selected = scope();
    selected.after = Some(reader.anchor(&format!("message:{}", anchor.id), false)?);
    let read = reader.snapshot(selected, 200)?;
    assert_eq!(read.events.len(), 2);
    assert!(
        read.events
            .iter()
            .all(|e| e["time"].as_str().unwrap() > "1970-01-01T00:00:02.000Z")
    );
    let mut selected = scope();
    selected.from = 3000;
    selected.to = 4000;
    selected.kinds = vec!["breakpoint".into()];
    let before = reader.snapshot(selected, 200)?;
    assert_eq!(before.events.len(), 1);
    let db = rusqlite::Connection::open(&path)?;
    db.execute(
        "UPDATE timeline_entries SET time=5000 WHERE id=?1",
        [breakpoint],
    )?;
    let next = reader.next(&before.next_cursor, 200)?;
    assert_eq!(next.events.len(), 1);
    assert_eq!(next.events[0]["operation"], "delete");
    assert_eq!(reader.anchor(&format!("entry:{breakpoint}"), true)?.0, 5000);
    Ok(())
}
#[test]
fn old_database_backfills_once_and_foreign_cursors_are_rejected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("old.sqlite");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch(
        include_str!("../schema.sql")
            .split("-- Durable cursor feed")
            .next()
            .unwrap(),
    )?;
    db.execute(
        "INSERT INTO utterances VALUES(42,1000,'Them','Existing recording')",
        [],
    )?;
    drop(db);
    Store::open(&path)?;
    let reader = Reader::open(&path)?;
    let first = reader.snapshot(scope(), 200)?;
    assert_eq!(first.events.len(), 1);
    Store::open(&path)?;
    assert!(
        reader.next(&first.next_cursor, 200)?.events.is_empty(),
        "Reopen duplicated the backfill"
    );
    let other = dir.path().join("other.sqlite");
    Store::open(&other)?;
    assert!(Reader::open(&other)?.next(&first.next_cursor, 200).is_err());
    assert!(reader.next("garbage", 200).is_err());
    Ok(())
}
#[test]
fn gcf_and_json_preserve_full_activity_payload_and_special_characters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("activity.sqlite");
    let store = Store::open(&path)?;
    let value = json!({"event_id":"native-1","time":1000,"application":"Browser","action":"click","url":"https://example.test/?q=|#full","metadata":{"text":"# header | value\n\"quoted\" 🐝".repeat(1000),"future":[null,true,{"x":1}]}});
    let event = serde_json::from_value(value)?;
    store.ingest_activity(event)?;
    let reader = Reader::open(&path)?;
    let full = reader.activity("activity:native-1")?;
    let encoded = gcf::encode_generic(&full).map_err(anyhow::Error::msg)?;
    assert_eq!(
        gcf::decode_generic(&encoded).map_err(anyhow::Error::msg)?,
        full
    );
    let page = reader.snapshot(scope(), 200)?;
    assert_eq!(page.events.len(), 1);
    assert!(page.events[0].get("metadata").is_none());
    assert_eq!(page.events[0]["url"], "https://example.test/?q=|#full");
    Ok(())
}
#[test]
fn deleting_comments_and_transcript_emits_tombstones_in_the_original_day() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cascade.sqlite");
    let store = Store::open(&path)?;
    let utterance = store.ingest_segment(&segment(5000, "Speech"))?.unwrap();
    store.reply(utterance.id, "Legacy comment")?;
    let reader = Reader::open(&path)?;
    let mut selected = scope();
    selected.from = 4000;
    let first = reader.snapshot(selected, 200)?;
    assert_eq!(first.events.len(), 2);
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    db.execute("DELETE FROM replies WHERE utterance=?1", [utterance.id])?;
    db.execute("DELETE FROM utterances WHERE id=?1", [utterance.id])?;
    let next = reader.next(&first.next_cursor, 200)?;
    assert_eq!(next.events.len(), 2);
    assert!(next.events.iter().all(|e| e["operation"] == "delete"));
    Ok(())
}

#[test]
fn malformed_scopes_cursor_versions_limits_and_future_positions_are_rejected() -> Result<()> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("invalid.sqlite");
    Store::open(&db)?.ingest_segment(&segment(1000, "One"))?;
    let r = Reader::open(&db)?;
    for (from, to, kinds) in [
        (1, 1, vec!["transcript".into()]),
        (2, 1, vec!["transcript".into()]),
        (0, 1000, vec![]),
        (0, 1000, vec!["unknown".into()]),
    ] {
        assert!(
            r.snapshot(
                Scope {
                    from,
                    to,
                    kinds,
                    after: None
                },
                200
            )
            .is_err()
        );
    }
    for limit in [0, 2001] {
        assert!(r.snapshot(scope(), limit).is_err());
        assert!(r.days(limit).is_err());
    }
    assert!(r.next(&"x".repeat(16385), 200).is_err());
    for cursor in ["bad", "wl1.!", "wl1.e30"] {
        assert!(r.next(cursor, 200).is_err());
    }
    let page = r.snapshot(scope(), 200)?;
    let encoded = page
        .next_cursor
        .strip_prefix("wl1.")
        .ok_or_else(|| anyhow::anyhow!("Cursor prefix"))?;
    let original: Value = serde_json::from_slice(&B64.decode(encoded)?)?;
    // Exercise the size guard with otherwise valid cursors; invalid base64
    // would fail later and could conceal a broken allocation limit.
    for raw_size in [12_285, 12_288] {
        let mut cursor = original.clone();
        cursor["padding"] = json!("");
        let overhead = serde_json::to_vec(&cursor)?.len();
        cursor["padding"] = json!("x".repeat(raw_size - overhead));
        let cursor = format!("wl1.{}", B64.encode(serde_json::to_vec(&cursor)?));
        if raw_size == 12_285 {
            assert_eq!(cursor.len(), 16_384);
            assert!(r.next(&cursor, 200).is_ok());
        } else {
            assert!(cursor.len() > 16_384);
            assert!(r.next(&cursor, 200).is_err());
        }
    }
    for change in [
        json!({"version":2}),
        json!({"scope":{"from":2,"to":1,"kinds":["transcript"],"after":null}}),
        json!({"position":{"phase":"snapshot","watermark":i64::MAX,"after":null}}),
        json!({"position":{"phase":"updates","after":i64::MAX}}),
        json!({"position":{"phase":"updates","after":-1}}),
    ] {
        let mut cursor = original.clone();
        for (k, v) in change
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("Invalid fixture"))?
        {
            cursor[k] = v.clone();
        }
        assert!(
            r.next(
                &format!("wl1.{}", B64.encode(serde_json::to_vec(&cursor)?)),
                200
            )
            .is_err(),
            "{change}"
        );
    }
    Ok(())
}

#[test]
fn updates_respect_exclusive_end_single_kind_and_after_anchor_boundaries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("boundaries.sqlite");
    let store = Store::open(&path)?;
    let r = Reader::open(&path)?;
    let earlier_id = store.add_timeline_entry(1500, "Earlier ID, later time", false)?;
    let anchor = store.add_timeline_entry(1000, "Anchor", false)?;
    let selected = Scope {
        from: 0,
        to: 2000,
        kinds: vec!["note".into()],
        after: Some((1000, format!("entry:{anchor}"))),
    };
    let initial = r.snapshot(selected, 1)?;
    assert_eq!(initial.events.len(), 1);
    assert_eq!(event_id(&initial.events[0]), format!("entry:{earlier_id}"));
    // Newer timestamps and later IDs at the anchor's timestamp both count.
    let same_time = store.add_timeline_entry(1000, "Same minute, later note", false)?;
    let later = store.add_timeline_entry(1500, "Later note", false)?;
    let first = r.next(&initial.next_cursor, 1)?;
    assert_eq!(first.events.len(), 1);
    assert_eq!(event_id(&first.events[0]), format!("entry:{same_time}"));
    assert_eq!(first.events[0]["operation"], "upsert");
    assert!(first.has_more);
    let second = r.next(&first.next_cursor, 1)?;
    assert_eq!(event_id(&second.events[0]), format!("entry:{later}"));
    assert_eq!(second.events[0]["operation"], "upsert");
    assert!(!second.has_more);

    let db = rusqlite::Connection::open(&path)?;
    db.execute(
        "UPDATE timeline_entries SET body='Edited note' WHERE id=?1",
        [later],
    )?;
    let edited = r.next(&second.next_cursor, 1)?;
    assert_eq!(edited.events[0]["operation"], "upsert");
    assert_eq!(edited.events[0]["text"], "Edited note");
    // An entry exactly at `to` leaves the range, producing a tombstone at its
    // previous timestamp rather than exposing the out-of-range update.
    db.execute("UPDATE timeline_entries SET time=2000 WHERE id=?1", [later])?;
    let moved = r.next(&edited.next_cursor, 1)?;
    assert_eq!(moved.events[0]["operation"], "delete");
    assert_eq!(moved.events[0]["time"], "1970-01-01T00:00:01.500Z");
    assert!(moved.events[0].get("text").is_none());

    // Changing kind must also leave a single-kind read, even at the same time.
    db.execute(
        "UPDATE timeline_entries SET breakpoint=1 WHERE id=?1",
        [same_time],
    )?;
    let changed_kind = r.next(&moved.next_cursor, 1)?;
    assert_eq!(changed_kind.events.len(), 1);
    assert_eq!(changed_kind.events[0]["operation"], "delete");
    assert_eq!(changed_kind.events[0]["kind"], "note");
    assert!(r.next(&changed_kind.next_cursor, 1)?.events.is_empty());

    // Moving to the anchor time with an earlier ID, or moving to an earlier
    // time with a later ID, must not turn excluded data into an upsert.
    db.execute(
        "UPDATE timeline_entries SET time=1000 WHERE id=?1",
        [earlier_id],
    )?;
    let before_key = r.next(&changed_kind.next_cursor, 1)?;
    assert_eq!(before_key.events[0]["operation"], "delete");
    db.execute("UPDATE timeline_entries SET time=1500 WHERE id=?1", [later])?;
    let returned = r.next(&before_key.next_cursor, 1)?;
    assert_eq!(returned.events[0]["operation"], "upsert");
    db.execute("UPDATE timeline_entries SET time=500 WHERE id=?1", [later])?;
    let before_time = r.next(&returned.next_cursor, 1)?;
    assert_eq!(before_time.events[0]["operation"], "delete");
    db.execute(
        "UPDATE timeline_entries SET time=1500 WHERE id=?1",
        [anchor],
    )?;
    let moved_anchor = r.next(&before_time.next_cursor, 1)?;
    assert_eq!(moved_anchor.events[0]["operation"], "upsert");
    db.execute(
        "UPDATE timeline_entries SET time=1000 WHERE id=?1",
        [anchor],
    )?;
    let excluded_anchor = r.next(&moved_anchor.next_cursor, 1)?;
    assert_eq!(excluded_anchor.events[0]["operation"], "delete");
    assert!(r.next(&excluded_anchor.next_cursor, 1)?.events.is_empty());
    Ok(())
}

#[test]
fn an_empty_database_cursor_can_resume_the_first_event_without_moving_a_snapshot_watermark()
-> Result<()> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("empty.sqlite");
    let store = Store::open(&path)?;
    let reader = Reader::open(&path)?;
    let empty = reader.snapshot(scope(), 1)?;
    assert!(empty.events.is_empty());
    assert!(!empty.has_more);
    assert_eq!(empty.through_sequence, 0);
    assert!(reader.next(&empty.next_cursor, 1)?.events.is_empty());
    let mut frozen: Value =
        serde_json::from_slice(&B64.decode(empty.next_cursor.strip_prefix("wl1.").unwrap())?)?;
    frozen["position"] = json!({"phase":"snapshot","watermark":0,"after":null});
    let frozen = format!("wl1.{}", B64.encode(serde_json::to_vec(&frozen)?));
    let entry = store.add_timeline_entry(1000, "First note", false)?;
    let first = reader.next(&empty.next_cursor, 1)?;
    assert_eq!(first.events.len(), 1);
    assert_eq!(event_id(&first.events[0]), format!("entry:{entry}"));
    assert_eq!(first.events[0]["time"], "1970-01-01T00:00:01.000Z");
    let snapshot = reader.next(&frozen, 1)?;
    assert!(
        snapshot.events.is_empty(),
        "An empty frozen snapshot picked up a later commit"
    );
    assert_eq!(snapshot.through_sequence, 0);
    assert_eq!(reader.next(&snapshot.next_cursor, 1)?.events.len(), 1);
    Ok(())
}
#[test]
fn range_resolution_complete_activity_and_day_counts_preserve_exact_values() -> Result<()> {
    use team_up_gpui_spike::{Note, Span};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("lookup.sqlite");
    let store = Store::open(&path)?;
    store.save(&Note {
        span: Span::new(1234, 5678)?,
        label: "Saved range".into(),
        body: "Description".into(),
    })?;
    store.ingest_segment(&segment(1000, "Speech"))?;
    store.add_timeline_entry(2000, "One", false)?;
    store.add_timeline_entry(3000, "Two", false)?;
    store.add_timeline_entry(4000, "Old breakpoint", true)?;
    store.add_timeline_entry(86_401_000, "Next day", false)?;
    let payload = json!({"event_id":"details","time":5000,"application":"Chrome","action":"navigation","url":"https://example.test","metadata":{"children":[1,2,3],"unknown":"preserved"}});
    let event = serde_json::from_value::<team_up_gpui_spike::activity::ActivityPayload>(payload)?;
    let payload = serde_json::to_value(&event)?;
    store.ingest_activity(event)?;
    let r = Reader::open(&path)?;
    assert_eq!(r.span("span:1")?, (1234, 5679));
    assert_eq!(r.span("1")?, (1234, 5679));
    assert!(r.span("span:999").is_err());
    assert!(r.span("bad-id").is_err());
    assert_eq!(r.activity("activity:details")?["payload"], payload);
    assert_eq!(r.activity("details")?["schema"], "worklog.activity.v1");
    assert!(r.activity("missing").is_err());
    let days = r.days(2)?;
    assert_eq!(days["days"].as_array().unwrap().len(), 2);
    assert_eq!(
        days["days"][0],
        json!({"day":"1970-01-02","counts":{"note":1}})
    );
    assert_eq!(
        days["days"][1],
        // The saved legacy range also owns its two endpoint records.
        json!({"day":"1970-01-01","counts":{"note":2,"breakpoint":3,"transcript":1,"span":1,"activity":1}})
    );
    assert_eq!(r.days(1)?["days"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn uuid_anchors_and_multi_page_updates_preserve_each_final_utterance() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("uuid.sqlite");
    let store = Store::open(&db)?;
    let speech = segment(1000, "First");
    let id = store
        .ingest_segment(&speech)?
        .ok_or_else(|| anyhow::anyhow!("Missing message"))?
        .id;
    let r = Reader::open(&db)?;
    assert_eq!(
        r.anchor(&speech.id.to_string(), false)?,
        (1000, format!("message:{id}"))
    );
    let initial = r.snapshot(scope(), 200)?;
    for n in 2..5 {
        store.ingest_segment(&segment(n * 1000, &format!("Speech {n}")))?;
    }
    let mut cursor = initial.next_cursor;
    let mut texts = Vec::new();
    loop {
        let page = r.next(&cursor, 1)?;
        texts.extend(
            page.events
                .iter()
                .filter_map(|e| e["text"].as_str())
                .map(str::to_owned),
        );
        cursor = page.next_cursor;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(texts, vec!["Speech 2", "Speech 3", "Speech 4"]);
    assert!(r.next(&cursor, 200)?.events.is_empty());
    Ok(())
}
