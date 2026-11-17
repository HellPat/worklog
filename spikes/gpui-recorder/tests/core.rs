use anyhow::Result;
use team_up_gpui_spike::*;
#[test]
fn ranges_preserve_direction_bounds_and_precision() -> Result<()> {
    let s = Span::new(100, 200)?;
    assert_eq!(s, Span { from: 100, to: 200 });
    assert_eq!(Span::new(200, 100)?, s);
    assert!(Span::new(100, 100).is_err());
    for (t, yes) in [
        (99, false),
        (100, true),
        (150, true),
        (200, true),
        (201, false),
    ] {
        assert_eq!(s.contains(t), yes);
    }
    for (f, t) in [
        (-0.5, 100),
        (0., 100),
        (0.123, 112),
        (0.126, 113),
        (0.5, 150),
        (1., 200),
        (1.5, 200),
    ] {
        assert_eq!(s.at(f), t);
    }
    Ok(())
}
#[test]
fn extent_uses_only_activity_and_preserves_gaps() -> Result<()> {
    let samples = vec![
        Sample {
            time: 0,
            me: 0.,
            them: 0.,
        },
        Sample {
            time: 90,
            me: 0.,
            them: 0.2,
        },
        Sample {
            time: 10,
            me: 0.3,
            them: 0.,
        },
        Sample {
            time: 100,
            me: 0.,
            them: 0.,
        },
    ];
    assert_eq!(extent(&samples)?, Span { from: 10, to: 90 });
    assert!(extent(&[]).is_err());
    assert!(extent(&samples[..1]).is_err());
    assert!(extent(&samples[1..2]).is_err());
    Ok(())
}
#[test]
fn local_time_and_full_hour_ticks() -> Result<()> {
    let a = parse_local("08:42:00.123")?;
    assert_eq!(local(a, true), "08:42:00.123");
    assert_eq!(local(a, false), "08:42");
    assert_eq!(local(i64::MAX, false), "");
    assert!(parse_local("bad").is_err());
    let h = parse_local("09:00:00.000")?;
    assert_eq!(hours(Span::new(a, h)?), vec![h]);
    assert!(hours(Span::new(a, h - 1)?).is_empty());
    assert_eq!(
        hours(Span::new(h, h + 7_200_000)?),
        vec![h + 3_600_000, h + 7_200_000]
    );
    Ok(())
}
#[test]
fn sqlite_roundtrip_and_validation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sample.sqlite");
    let mut store = Store::open(&path)?;
    store.seed()?;
    store.seed()?;
    let u = store.utterances()?;
    assert_eq!(u.len(), 5);
    assert_eq!(u[0].id, 0);
    assert_eq!(u[0].speaker, "Me");
    assert_eq!(u[0].time, parse_local("14:30:04.120")?);
    assert_eq!(u[4].id, 4);
    assert!(u[4].text.contains("latest text"));
    let note = Note {
        span: Span::new(12, 36)?,
        label: "Planning".into(),
        body: "Keep this locally".into(),
    };
    store.save(&note)?;
    assert!(
        store
            .save(&Note {
                label: " \t".into(),
                ..note.clone()
            })
            .is_err()
    );
    assert!(
        store
            .save(&Note {
                span: Span { from: 20, to: 20 },
                ..note.clone()
            })
            .is_err()
    );
    assert!(
        store
            .save(&Note {
                span: Span { from: 20, to: 19 },
                ..note.clone()
            })
            .is_err()
    );
    assert!(store.reply(0, " \n ").is_err());
    assert!(store.reply(99, "no parent").is_err());
    store.reply(0, "First reply")?;
    store.reply(0, "Second reply")?;
    store.reply(1, "Other thread")?;
    drop(store);
    let reopened = Store::open(&path)?;
    assert_eq!(reopened.notes()?, vec![note]);
    assert_eq!(reopened.replies(0)?, vec!["First reply", "Second reply"]);
    assert_eq!(reopened.replies(1)?, vec!["Other thread"]);
    assert!(reopened.replies(4)?.is_empty());
    Ok(())
}
#[test]
fn fixture_matches_explicit_activity_contract() -> Result<()> {
    let dual = fixture(false)?;
    let solo = fixture(true)?;
    assert_eq!(dual.len(), 405);
    assert_eq!(solo.len(), 405);
    let start = parse_local("08:42:00.000")?;
    for (i, (d, s)) in dual.iter().zip(&solo).enumerate() {
        assert_eq!(d.time, start + i as i64 * 60_000);
        assert_eq!(s.time, d.time);
        assert_eq!(s.them, 0.);
        assert_eq!(d.me, s.me);
        let active = (i < 37 || (348..=404).contains(&i)) && i % 4 != 0;
        assert_eq!(
            d.me,
            if active {
                ((i * 17 % 61) + 20) as f64 / 100.
            } else {
                0.
            }
        );
        assert_eq!(
            d.them,
            if (348..=404).contains(&i) && i % 3 != 0 {
                ((i * 13 % 57) + 18) as f64 / 100.
            } else {
                0.
            }
        );
    }
    assert_eq!(
        extent(&dual)?,
        Span {
            from: start + 60_000,
            to: start + 404 * 60_000
        }
    );
    assert_eq!(
        extent(&solo)?,
        Span {
            from: start + 60_000,
            to: start + 403 * 60_000
        }
    );
    Ok(())
}

#[test]
fn activity_track_keeps_turns_silence_and_overlap_distinct() {
    let samples: Vec<_> = [(1., 0.), (1., 0.), (0., 1.), (0., 0.), (1., 1.)]
        .into_iter()
        .enumerate()
        .map(|(i, (me, them))| Sample {
            time: i as i64 * 60_000,
            me,
            them,
        })
        .collect();
    assert_eq!(
        activity_runs(&samples),
        vec![
            (
                Span {
                    from: 0,
                    to: 120_000
                },
                1
            ),
            (
                Span {
                    from: 120_000,
                    to: 180_000
                },
                2
            ),
            (
                Span {
                    from: 240_000,
                    to: 300_000
                },
                3
            ),
        ]
    );
}

#[test]
fn day_track_includes_the_last_sample_and_rounds_to_hours() -> Result<()> {
    let span = day_extent(&fixture(false)?)?;
    assert_eq!(local(span.from, false), "08:00");
    assert_eq!(local(span.to, false), "16:00");
    assert_eq!(day_extent(&fixture(true)?)?, span);
    Ok(())
}

#[test]
fn message_boundaries_include_exact_first_and_last_messages() {
    let messages: Vec<_> = [100, 200, 300]
        .into_iter()
        .enumerate()
        .map(|(i, time)| Utterance {
            id: i as i64,
            time,
            speaker: "Me".into(),
            text: "Example".into(),
        })
        .collect();
    let span = message_span(&messages, 1, 1).unwrap_or(Span { from: 0, to: 0 });
    assert_eq!(span, Span { from: 200, to: 201 });
    assert!(!span.contains(100));
    assert!(span.contains(200));
    assert!(!span.contains(300));
    assert_eq!(
        message_span(&messages, 0, 2),
        Some(Span { from: 100, to: 301 })
    );
    assert_eq!(message_span(&messages, 2, 1), None);
    assert_eq!(message_span(&messages, 0, 3), None);
}

#[test]
fn declarative_schema_upgrade_preserves_rows_and_is_repeatable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("upgrade.sqlite");
    reconcile_schema(
        &path,
        "CREATE TABLE records(id INTEGER PRIMARY KEY, item TEXT NOT NULL);",
    )?;
    let db = rusqlite::Connection::open(&path)?;
    db.execute("INSERT INTO records VALUES(1,'preserve me')", [])?;
    drop(db);
    let desired = "CREATE TABLE records(id INTEGER PRIMARY KEY, item TEXT NOT NULL, detail TEXT DEFAULT 'added');";
    reconcile_schema(&path, desired)?;
    reconcile_schema(&path, desired)?;
    let db = rusqlite::Connection::open(&path)?;
    let row: (String, String) =
        db.query_row("SELECT item,detail FROM records WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!(row, ("preserve me".into(), "added".into()));
    assert!(reconcile_schema(&path, "THIS IS NOT SQL").is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn pre_sqldef_spike_schema_upgrades_without_losing_messages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.sqlite");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE utterances(id INTEGER PRIMARY KEY,time INTEGER NOT NULL,speaker TEXT NOT NULL,text TEXT NOT NULL); CREATE TABLE notes(id INTEGER PRIMARY KEY,start INTEGER NOT NULL,end INTEGER NOT NULL,label TEXT NOT NULL,body TEXT NOT NULL,CHECK(end>start)); INSERT INTO utterances VALUES(0,100,'Me','Keep this'); INSERT INTO notes VALUES(0,90,110,'Label','Body');")?;
    drop(db);
    let store = Store::open(&path)?;
    assert_eq!(store.utterances()?[0].text, "Keep this");
    assert_eq!(store.notes()?[0].body, "Body");
    drop(store);
    Store::open(&path)?;
    Ok(())
}

#[test]
fn editing_a_saved_span_updates_instead_of_duplicating_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("edit.sqlite");
    let mut store = Store::open(&path)?;
    store.seed()?;
    let original = Note {
        span: Span {
            from: parse_local("14:30:00.000")?,
            to: parse_local("14:32:00.000")?,
        },
        label: "Planning".into(),
        body: "Original".into(),
    };
    store.save(&original)?;
    for label in ["", " \t", "Untitled span", " Untitles Span "] {
        let invalid = Note {
            label: label.into(),
            ..original.clone()
        };
        assert!(store.save(&invalid).is_err());
        assert!(store.update_note(&original, &invalid).is_err());
        assert_eq!(store.notes()?, vec![original.clone()]);
    }
    let edited = Note {
        span: Span {
            from: parse_local("14:32:00.000")?,
            to: parse_local("14:34:00.000")?,
        },
        label: "Revised".into(),
        body: "Keep detail".into(),
    };
    store.update_note(&original, &edited)?;
    assert_eq!(store.notes()?, vec![edited]);
    let db = rusqlite::Connection::open(path)?;
    let links: i64 = db.query_row("SELECT count(*) FROM span_messages", [], |r| r.get(0))?;
    assert_eq!(links, 2);
    Ok(())
}

#[test]
fn captured_transcript_is_idempotent_persistent_and_links_existing_spans() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("captured.sqlite");
    let store = Store::open(&path)?;
    let start =
        chrono::DateTime::parse_from_rfc3339("2026-11-10T12:00:00Z")?.with_timezone(&chrono::Utc);
    let segment = team_up_gpui_spike::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start,
        end: start + chrono::Duration::seconds(3),
        text: "A real captured utterance".into(),
    };
    store.save(&Note {
        span: Span {
            from: start.timestamp_millis(),
            to: segment.end.timestamp_millis(),
        },
        label: "Decision".into(),
        body: String::new(),
    })?;
    assert!(store.ingest_segment(&segment)?.is_some());
    assert!(store.ingest_segment(&segment)?.is_none());
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(store.utterances()?.len(), 1);
    assert_eq!(store.utterances()?[0].text, segment.text);
    assert_eq!(
        store.recorded_activity()?,
        vec![(
            Span {
                from: start.timestamp_millis(),
                to: segment.end.timestamp_millis()
            },
            1
        )]
    );
    let db = rusqlite::Connection::open(path)?;
    let links: i64 = db.query_row("SELECT count(*) FROM span_messages", [], |r| r.get(0))?;
    assert_eq!(links, 1);
    Ok(())
}
#[test]
fn real_source_activity_preserves_true_overlaps_and_silence() {
    use team_up_gpui_spike::combine_activity;
    assert_eq!(
        combine_activity(&[
            (Span { from: 0, to: 10 }, 1),
            (Span { from: 5, to: 15 }, 2),
            (Span { from: 20, to: 25 }, 1)
        ]),
        vec![
            (Span { from: 0, to: 5 }, 1),
            (Span { from: 5, to: 10 }, 3),
            (Span { from: 10, to: 15 }, 2),
            (Span { from: 20, to: 25 }, 1)
        ]
    );
    assert_eq!(
        combine_activity(&[(Span { from: 0, to: 10 }, 1), (Span { from: 5, to: 15 }, 1)]),
        vec![(Span { from: 0, to: 15 }, 1)]
    );
}

#[test]
fn timeline_notes_and_breakpoints_are_independent_and_survive_restart() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("notes.sqlite");
    let mut store = Store::open(&path)?;
    store.seed()?;
    let messages = store.utterances()?;
    let last = messages
        .last()
        .ok_or_else(|| anyhow::anyhow!("Missing fixture"))?;
    let time = last.time + 1;
    assert!(store.add_timeline_entry(time, "  ", false).is_err());
    store.add_timeline_entry(time, " A useful note ", false)?;
    store.add_timeline_entry(time + 1, "", true)?;
    store.add_timeline_entry(time + 2, "Next topic", true)?;
    // A standalone note on a later day cannot accidentally attach to yesterday.
    store.add_timeline_entry(time + 86_400_000, "New day", false)?;
    assert!(store.notes()?.is_empty());
    drop(store);
    let store = Store::open(&path)?;
    let entries = store.timeline_entries()?;
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].body, "A useful note");
    assert_eq!(entries[0].utterance_id, Some(last.id));
    assert!(!entries[0].breakpoint);
    assert!(entries[1].breakpoint);
    assert!(entries[1].body.is_empty());
    assert_eq!(entries[2].body, "Next topic");
    assert_eq!(entries[3].utterance_id, None);
    assert_eq!(store.utterances()?.len(), messages.len());
    Ok(())
}

#[test]
fn day_minimap_advances_without_speech_and_handles_dst() -> Result<()> {
    use team_up_gpui_spike::{day_time_span, time_at_timeline_y, timeline_y_at};
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-10T12:34:56+01:00")?.timestamp_millis();
    let day =
        chrono::NaiveDate::from_ymd_opt(2026, 11, 10).ok_or_else(|| anyhow::anyhow!("Date"))?;
    let live = day_time_span(day, now);
    assert_eq!(live.to, now);
    assert_eq!(day_time_span(day, now + 1000).to, now + 1000);
    assert_eq!(day_time_span(day, now + 1000).from, live.from);
    for (date, hours) in [("2026-03-29", 23), ("2026-10-25", 25), ("2026-11-09", 24)] {
        let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
        let span = day_time_span(date, now);
        assert_eq!(span.to - span.from, hours * 3_600_000);
    }
    let span = Span { from: 0, to: 1000 };
    let anchors = [(200, 20.), (500, 80.), (900, 160.)];
    assert_eq!(time_at_timeline_y(&anchors, 50., 0., 200., span), 350);
    assert_eq!(timeline_y_at(&anchors, 350), Some(50.));
    assert_eq!(span.at(0.25), 250);
    Ok(())
}

#[test]
fn connected_breakpoints_keep_comments_and_labels_independent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ranges.sqlite");
    let store = Store::open(&path)?;
    let time =
        chrono::DateTime::parse_from_rfc3339("2026-10-14T10:15:00+02:00")?.timestamp_millis();
    let a = store.add_timeline_entry(time, "", true)?;
    let b = store.add_timeline_entry(time + 900_000, "", true)?;
    let comment = store.add_timeline_entry(time + 100_000, "Historical note", false)?;
    let note = Note {
        span: Span {
            from: time,
            to: time + 900_000,
        },
        label: "Research".into(),
        body: String::new(),
    };
    store.save_connected_span(&note, b, a)?;
    assert_eq!(store.timeline_entries()?.len(), 3);
    store.update_breakpoint_label(a, " Beginning ")?;
    assert!(store.update_breakpoint_label(comment, "Invalid").is_err());
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(store.notes()?.len(), 1);
    assert_eq!(store.timeline_entries()?.len(), 3);
    assert_eq!(store.timeline_entries()?[0].label, "Beginning");
    let refined = Note {
        span: Span {
            from: time,
            to: time + 1_200_000,
        },
        ..note.clone()
    };
    store.update_note(&note, &refined)?;
    assert_eq!(
        store
            .timeline_entries()?
            .iter()
            .find(|entry| entry.id == b)
            .map(|entry| entry.time),
        Some(time + 1_200_000)
    );
    store.remove_range(&refined)?;
    assert!(store.notes()?.is_empty());
    assert_eq!(store.timeline_entries()?.len(), 3);
    assert_eq!(
        store
            .timeline_entries()?
            .iter()
            .find(|entry| entry.id == comment)
            .map(|entry| entry.body.as_str()),
        Some("Historical note")
    );
    Ok(())
}

#[test]
fn legacy_spans_become_linked_breakpoints_without_losing_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy-ranges.sqlite");
    let old = include_str!("../schema.sql")
        .split("CREATE TABLE span_breakpoints")
        .next()
        .ok_or_else(|| anyhow::anyhow!("Schema"))?
        .replace("    \"label\" TEXT NOT NULL DEFAULT '',\n", "");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch(&old)?;
    db.execute(
        "INSERT INTO notes(start,end,label,body) VALUES(100,200,'Existing range','Keep me')",
        [],
    )?;
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path)?;
        assert_eq!(store.notes()?.len(), 1);
        assert_eq!(store.notes()?[0].body, "Keep me");
        assert_eq!(store.timeline_entries()?.len(), 2);
        assert!(
            store
                .timeline_entries()?
                .iter()
                .all(|entry| entry.breakpoint && entry.label.is_empty())
        );
    }
    Ok(())
}

#[test]
fn range_gesture_distinguishes_clicks_and_marks_both_directions() {
    let mut click = RangeGesture::new(100, 20.);
    assert_eq!(click.update(500, 23.), None);
    assert!(!click.is_marking());
    assert_eq!(click.update(500, 24.), Some(Span { from: 100, to: 500 }));
    assert!(click.is_marking());
    assert_eq!(click.update(50, 19.), Some(Span { from: 50, to: 100 }));
}

#[test]
fn native_activity_survives_restart_without_truncation_or_day_leakage() -> Result<()> {
    use activity::{ActivityPayload, CaptureMessage, parse_message};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("activity.sqlite");
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 25).unwrap();
    let start = day_time_span(day, 0).from;
    let end = day_time_span(day.succ_opt().unwrap(), 0).from;
    assert_eq!(end - start, 25 * 3_600_000);
    let raw = serde_json::json!({"type":"activity", "event_id":"native-1", "time":end-1,
        "application":"Browser", "action":"accessibility", "url":"https://example.org/path?q=full#fragment",
        "metadata":{"AXValue":"long text ".repeat(10000),"AXSelectedText":"all selected text", "unavailable":{"code":-25204}},
        "future_os_field":{"values":[1,true,null,"unfiltered"]}});
    let CaptureMessage::Activity(event) = parse_message(&raw.to_string())? else {
        panic!("expected activity")
    };
    let store = Store::open(&path)?;
    assert!(store.ingest_activity(event.clone())?.is_some());
    assert!(store.ingest_activity(event.clone())?.is_none());
    store.ingest_activity(ActivityPayload {
        event_id: "earlier".into(),
        time: start,
        ..event.clone()
    })?;
    store.ingest_activity(ActivityPayload {
        event_id: "next-day".into(),
        time: end,
        ..event.clone()
    })?;
    drop(store);
    let store = Store::open(&path)?;
    let entries = store.activity_for_day(day)?;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].event.time, start);
    assert_eq!(*entries[1].event, event);
    assert_eq!(
        serde_json::to_value(entries[1].event.as_ref())?["future_os_field"],
        raw["future_os_field"]
    );
    assert_eq!(store.activity_for_day(day.succ_opt().unwrap())?.len(), 1);
    assert!(store.activity_for_day(day.pred_opt().unwrap())?.is_empty());
    Ok(())
}

#[test]
fn streaming_speech_keeps_its_position_around_breakpoints_when_finalized() -> Result<()> {
    let earlier = Utterance {
        id: 1,
        time: 100,
        speaker: "Them".into(),
        text: "Earlier speech".into(),
    };
    let me = LiveUtterance {
        source: "microphone".into(),
        time: 200,
        text: "In progress".into(),
    };
    let them = LiveUtterance {
        source: "system audio".into(),
        time: 400,
        text: "Other speaker".into(),
    };
    let drafts = vec![them.clone(), me.clone()];
    let before = ordered_transcript_bubbles(&[earlier.clone()], &drafts);
    assert_eq!(
        before
            .iter()
            .map(|row| (row.time, row.speaker.as_str()))
            .collect::<Vec<_>>(),
        vec![(100, "Them"), (200, "Me"), (400, "Them")]
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("breakpoint.sqlite");
    let store = Store::open(&path)?;
    store.add_timeline_entry(300, "", true)?;
    store.add_timeline_entry(500, "Note after both speakers", false)?;
    let annotations = store.timeline_entries()?;
    let relative_positions = |rows: &[TranscriptBubble]| {
        annotations
            .iter()
            .map(|entry| rows.partition_point(|row| row.time < entry.time))
            .collect::<Vec<_>>()
    };
    // Finals may arrive in reverse order across the two capture streams.
    let them_final = Utterance {
        id: 2,
        time: them.time,
        speaker: "Them".into(),
        text: "Other speaker completed".into(),
    };
    let during = ordered_transcript_bubbles(
        &[earlier.clone(), them_final.clone()],
        std::slice::from_ref(&me),
    );
    assert_eq!(relative_positions(&before), relative_positions(&during));
    let me_final = Utterance {
        id: 3,
        time: me.time,
        speaker: "Me".into(),
        text: "In progress, now completed".into(),
    };
    let after = ordered_transcript_bubbles(&[them_final, me_final, earlier], &[]);
    assert_eq!(relative_positions(&before), relative_positions(&after));
    assert_eq!(
        after.iter().map(|row| row.time).collect::<Vec<_>>(),
        vec![100, 200, 400]
    );
    assert!(after.iter().all(|row| row.utterance_id.is_some()));
    drop(store);
    let saved = Store::open(&path)?.timeline_entries()?;
    assert_eq!(saved[0].time, 300);
    assert_eq!(saved[1].time, 500);
    Ok(())
}

#[test]
fn live_delta_growth_does_not_reorder_timeline_rows() {
    let mut drafts = vec![
        LiveUtterance {
            source: "microphone".into(),
            time: 200,
            text: "A few words".into(),
        },
        LiveUtterance {
            source: "system audio".into(),
            time: 200,
            text: "Simultaneous speech".into(),
        },
    ];
    let before = ordered_transcript_bubbles(&[], &drafts)
        .into_iter()
        .map(|row| (row.time, row.source))
        .collect::<Vec<_>>();
    drafts[0].text.push_str(&" and more words".repeat(50));
    drafts.reverse();
    let after = ordered_transcript_bubbles(&[], &drafts)
        .into_iter()
        .map(|row| (row.time, row.source))
        .collect::<Vec<_>>();
    assert_eq!(before, after);
}

#[test]
fn recorded_utterance_ends_and_actual_receipt_times_are_stored_separately() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("timings.sqlite");
    let store = team_up_gpui_spike::Store::open(&path)?;
    let start = chrono::DateTime::parse_from_rfc3339("2026-11-11T10:30:02+01:00")?
        .with_timezone(&chrono::Utc);
    let segment = team_up_gpui_spike::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start,
        end: start + chrono::Duration::seconds(7),
        text: "A complete recorded utterance".into(),
    };
    let before = chrono::Utc::now().timestamp_millis();
    let message = store
        .ingest_segment(&segment)?
        .ok_or_else(|| anyhow::anyhow!("Missing utterance"))?;
    let after = chrono::Utc::now().timestamp_millis();
    assert_eq!(
        store.utterance_ends()?.get(&message.id),
        Some(&segment.end.timestamp_millis())
    );
    let db = rusqlite::Connection::open(&path)?;
    let received: i64 = db.query_row(
        "SELECT received_at FROM transcript_audio WHERE utterance_id=?1",
        [message.id],
        |r| r.get(0),
    )?;
    assert!((before..=after).contains(&received));
    db.execute(
        "INSERT INTO utterances(time,speaker,text) VALUES(?1,'Me','Legacy import without an end')",
        [start.timestamp_millis()],
    )?;
    assert_eq!(
        store.utterance_ends()?.len(),
        1,
        "Legacy ends must not be invented"
    );
    Ok(())
}

#[test]
fn live_extent_and_coordinate_mapping_handle_empty_anchors_edges_and_bad_clocks() -> Result<()> {
    use chrono::TimeZone;
    let now = chrono_tz::Europe::Berlin
        .with_ymd_and_hms(2026, 11, 11, 12, 0, 0)
        .single()
        .ok_or_else(|| anyhow::anyhow!("Fixture clock"))?;
    let day = now.date_naive();
    let time = now.timestamp_millis();
    let span = Span {
        from: time - 1000,
        to: time + 1000,
    };
    assert_eq!(
        live_chart_span(span, day, time),
        Span {
            from: span.from,
            to: time
        }
    );
    let future = live_chart_span(
        Span {
            from: time + 100,
            to: time + 200,
        },
        day,
        time,
    );
    assert_eq!(local(future.from, false), "00:00");
    assert_eq!(future.to, time);
    assert_eq!(live_chart_span(span, day, time + 86400000), span);
    assert_eq!(live_chart_span(span, day, i64::MAX), span);
    assert_eq!(timeline_y_at(&[], 10), None);
    assert_eq!(timeline_y_at(&[(20, 20.), (10, 10.)], 5), Some(10.));
    assert_eq!(timeline_y_at(&[(20, 20.), (10, 10.)], 15), Some(15.));
    assert_eq!(timeline_y_at(&[(20, 20.), (10, 10.)], 25), Some(20.));
    assert_eq!(
        time_at_timeline_y(&[], 200., 0., 100., Span { from: 0, to: 1000 }),
        1000
    );
    assert_eq!(
        time_at_timeline_y(
            &[(100, f32::NAN)],
            -10.,
            0.,
            100.,
            Span { from: 0, to: 1000 }
        ),
        0
    );
    let overflow = vec![Utterance {
        id: 1,
        time: i64::MAX,
        speaker: "Me".into(),
        text: "last".into(),
    }];
    assert!(message_span(&overflow, 0, 0).is_none());
    Ok(())
}
#[test]
fn importing_transcripts_is_transactional_and_rejects_empty_or_malformed_content() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut store = Store::open(&d.path().join("imports.sqlite"))?;
    let file = d.path().join("fixture.json");
    for input in [
        "not-json",
        "{}",
        "[]",
        r#"[{"text":"No timestamp"}]"#,
        r#"[{"time":100,"text":"first"},{"time":200}]"#,
    ] {
        std::fs::write(&file, input)?;
        assert!(store.import_transcript(&file).is_err());
        assert!(store.utterances()?.is_empty());
    }
    std::fs::write(
        &file,
        r#"[{"time":100,"text":"First"},{"time":200,"text":"Second"}]"#,
    )?;
    store.import_transcript(&file)?;
    store.import_transcript(&file)?;
    assert_eq!(
        store
            .utterances()?
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>(),
        vec!["First", "Second"]
    );
    Ok(())
}
#[test]
fn transcript_ingestion_rejects_invalid_intervals_and_preserves_other_speakers() -> Result<()> {
    let d = tempfile::tempdir()?;
    let store = Store::open(&d.path().join("speech.sqlite"))?;
    let now = chrono::Utc::now();
    let mut s = model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "system audio".into(),
        start: now,
        end: now + chrono::Duration::seconds(1),
        text: "   ".into(),
    };
    assert!(store.ingest_segment(&s)?.is_none());
    assert!(store.utterances()?.is_empty());
    s.text = "Other speaker".into();
    s.end = now;
    assert!(store.ingest_segment(&s).is_err());
    s.end = now + chrono::Duration::seconds(1);
    let u = store
        .ingest_segment(&s)?
        .ok_or_else(|| anyhow::anyhow!("No utterance"))?;
    assert_eq!(u.speaker, "Them");
    assert!(store.ingest_segment(&s)?.is_none());
    assert_eq!(store.utterances()?.len(), 1);
    Ok(())
}
#[test]
fn legacy_connected_ranges_move_unlinked_endpoints_and_reject_reusing_linked_ones() -> Result<()> {
    let d = tempfile::tempdir()?;
    let store = Store::open(&d.path().join("legacy-ranges.sqlite"))?;
    let a = store.add_timeline_entry(100, "", true)?;
    let b = store.add_timeline_entry(200, "", true)?;
    let note = Note {
        span: Span { from: 50, to: 250 },
        label: "Imported range".into(),
        body: String::new(),
    };
    store.save_connected_span(&note, b, a)?;
    assert_eq!(
        store
            .timeline_entries()?
            .iter()
            .map(|e| e.time)
            .collect::<Vec<_>>(),
        vec![50, 250]
    );
    let changed = Note {
        span: Span { from: 40, to: 260 },
        label: "Second".into(),
        body: String::new(),
    };
    assert!(store.save_connected_span(&changed, a, b).is_err());
    assert_eq!(store.notes()?.len(), 1);
    let invalid = Note {
        span: Span { from: 10, to: 10 },
        label: "Invalid".into(),
        body: String::new(),
    };
    assert!(store.update_note(&note, &invalid).is_err());
    store.remove_range(&note)?;
    assert!(store.remove_range(&note).is_err());
    Ok(())
}
#[test]
fn stored_legacy_replies_are_kept_in_order_and_grouped_by_utterance() -> Result<()> {
    let d = tempfile::tempdir()?;
    let p = d.path().join("replies.sqlite");
    let mut store = Store::open(&p)?;
    store.seed()?;
    let first = store
        .utterances()?
        .first()
        .ok_or_else(|| anyhow::anyhow!("No fixture speech"))?
        .id;
    let db = rusqlite::Connection::open(p)?;
    for body in ["First comment", "Second comment"] {
        db.execute(
            "INSERT INTO replies(utterance,body) VALUES(?1,?2)",
            rusqlite::params![first, body],
        )?;
    }
    assert_eq!(
        store.all_replies()?.get(&first),
        Some(&vec![
            "First comment".to_owned(),
            "Second comment".to_owned()
        ])
    );
    Ok(())
}

#[test]
fn solo_speech_stays_centered_until_a_second_speaker_has_words() {
    let me = Utterance {
        id: 1,
        time: 1000,
        speaker: "Me".into(),
        text: "Thinking aloud".into(),
    };
    assert!(transcript_placements(&[]).is_empty());
    for placeholder in ["", "  ", "Listening…"] {
        let rows = ordered_transcript_bubbles(
            &[me.clone()],
            &[LiveUtterance {
                source: "system audio".into(),
                time: 2000,
                text: placeholder.into(),
            }],
        );
        assert_eq!(
            transcript_placements(&rows),
            [SpeechPlacement::Center, SpeechPlacement::Center]
        );
    }
    let rows = ordered_transcript_bubbles(
        &[me],
        &[LiveUtterance {
            source: "system audio".into(),
            time: 2000,
            text: "A reply".into(),
        }],
    );
    assert_eq!(
        transcript_placements(&rows),
        [SpeechPlacement::Right, SpeechPlacement::Left]
    );
}

#[test]
fn earlier_conversations_do_not_push_later_solo_speech_to_one_side() {
    for gap in [299_999, 300_000, 600_000] {
        let rows = ordered_transcript_bubbles(
            &[
                Utterance {
                    id: 1,
                    time: 1000,
                    speaker: "Them".into(),
                    text: "A call".into(),
                },
                Utterance {
                    id: 2,
                    time: 1000 + gap,
                    speaker: "mE".into(),
                    text: "My notes".into(),
                },
            ],
            &[],
        );
        assert_eq!(
            transcript_placements(&rows),
            if gap < 300_000 {
                vec![SpeechPlacement::Left, SpeechPlacement::Right]
            } else {
                vec![SpeechPlacement::Center, SpeechPlacement::Center]
            }
        );
    }
    let rows = ordered_transcript_bubbles(
        &[
            Utterance {
                id: 1,
                time: i64::MIN,
                speaker: "Them".into(),
                text: "Old".into(),
            },
            Utterance {
                id: 2,
                time: i64::MAX,
                speaker: "Me".into(),
                text: "New".into(),
            },
        ],
        &[],
    );
    assert_eq!(
        transcript_placements(&rows),
        [SpeechPlacement::Center, SpeechPlacement::Center]
    );
}

#[test]
fn finalizing_a_reply_keeps_the_conversation_layout() {
    let me = Utterance {
        id: 1,
        time: 1000,
        speaker: "Me".into(),
        text: "Hello".into(),
    };
    let live = ordered_transcript_bubbles(
        &[me.clone()],
        &[LiveUtterance {
            source: "system audio".into(),
            time: 2000,
            text: "Hi".into(),
        }],
    );
    let finished = ordered_transcript_bubbles(
        &[
            me,
            Utterance {
                id: 2,
                time: 2000,
                speaker: "Them".into(),
                text: "Hi there".into(),
            },
        ],
        &[],
    );
    assert_eq!(
        transcript_placements(&live),
        transcript_placements(&finished)
    );
}

#[test]
fn overlap_groups_require_real_cross_speaker_intersections() {
    let utterance = |id, time, speaker: &str| Utterance {
        id,
        time,
        speaker: speaker.into(),
        text: "Speech".into(),
    };
    let rows = ordered_transcript_bubbles(
        &[
            utterance(1, 0, "Them"),
            utterance(2, 12_000, "Me"),
            utterance(3, 25_000, "Them"),
        ],
        &[],
    );
    let mut ends = [(1, 24_000), (2, 13_000), (3, 28_000)].into();
    assert_eq!(speech_overlap_groups(&rows, &ends, 0), [0..2]);
    ends.insert(1, 12_000); // Touching endpoints are turn-taking, not overlap.
    assert!(speech_overlap_groups(&rows, &ends, 0).is_empty());
    ends.remove(&1); // Missing end time is not evidence of overlap.
    assert!(speech_overlap_groups(&rows, &ends, 0).is_empty());
    let live = ordered_transcript_bubbles(
        &[utterance(1, 0, "Them")],
        &[LiveUtterance {
            source: "microphone".into(),
            time: 12_000,
            text: "Yep".into(),
        }],
    );
    ends.insert(1, 24_000);
    assert_eq!(speech_overlap_groups(&live, &ends, 13_000), [0..2]);
    let same =
        ordered_transcript_bubbles(&[utterance(1, 0, "Me"), utterance(2, 12_000, "Me")], &[]);
    assert!(speech_overlap_groups(&same, &ends, 0).is_empty());
}
