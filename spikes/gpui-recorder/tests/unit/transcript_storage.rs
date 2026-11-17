use super::*;
fn segment(from: i64, to: i64, source: &str) -> model::Segment {
    model::Segment {
        id: uuid::Uuid::new_v4(),
        source: source.into(),
        start: chrono::DateTime::from_timestamp_millis(from).unwrap(),
        end: chrono::DateTime::from_timestamp_millis(to).unwrap(),
        text: "  Saved words  ".into(),
    }
}

#[test]
fn unavailable_transcript_metadata_does_not_save_partial_speech_or_consume_its_identity()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(&directory.path().join("unavailable-metadata.sqlite"))?;
    let input = segment(1000, 2000, "microphone");
    let cursor = store.change_cursor()?;
    store
        .connection
        .execute_batch("ALTER TABLE transcript_audio RENAME TO unavailable_transcript_audio")?;
    let error = store.ingest_segment(&input).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no such table: transcript_audio")
    );
    assert!(store.utterances()?.is_empty());
    assert_eq!(store.change_cursor()?, cursor);

    store
        .connection
        .execute_batch("ALTER TABLE unavailable_transcript_audio RENAME TO transcript_audio")?;
    let saved = store.ingest_segment(&input)?.unwrap();
    assert_eq!(store.segment_for_message(saved.id)?.id, input.id);
    assert_eq!(store.utterances()?.len(), 1);
    assert!(store.ingest_segment(&input)?.is_none());
    Ok(())
}

#[test]
fn malformed_stored_identifiers_and_times_return_errors_without_panicking() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(&directory.path().join("corrupt.sqlite"))?;
    let input = segment(1000, 2000, "microphone");
    let message = store.ingest_segment(&input)?.unwrap();
    store
        .connection
        .execute("UPDATE transcript_audio SET id='not-a-uuid'", [])?;
    assert!(
        store
            .segment_for_message(message.id)
            .unwrap_err()
            .is::<uuid::Error>()
    );
    store
        .connection
        .execute("UPDATE transcript_audio SET id=?1", [input.id.to_string()])?;
    store
        .connection
        .execute("UPDATE utterances SET time=?1", [i64::MAX])?;
    assert_eq!(
        store
            .segment_for_message(message.id)
            .unwrap_err()
            .to_string(),
        "Invalid segment start"
    );
    store
        .connection
        .execute("UPDATE utterances SET time=1000", [])?;
    store
        .connection
        .execute("UPDATE transcript_audio SET \"end\"=?1", [i64::MAX])?;
    assert_eq!(
        store
            .segment_for_message(message.id)
            .unwrap_err()
            .to_string(),
        "Invalid segment end"
    );
    assert!(store.segment_for_message(message.id + 1).is_err());
    assert!(store.message_for_segment(uuid::Uuid::new_v4())?.is_none());
    Ok(())
}

#[test]
fn transcript_metadata_is_atomic_and_a_failed_insert_can_be_retried_with_the_same_identity()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(&directory.path().join("atomic.sqlite"))?;
    let input = segment(1000, 2000, "microphone");
    let cursor = store.change_cursor()?;
    store.connection.execute_batch("CREATE TEMP TRIGGER reject_transcript_metadata BEFORE INSERT ON transcript_audio BEGIN SELECT RAISE(ABORT,'canned metadata failure'); END;")?;
    assert!(
        store
            .ingest_segment(&input)
            .unwrap_err()
            .to_string()
            .contains("canned metadata failure")
    );
    assert!(store.utterances()?.is_empty());
    assert!(store.utterance_ends()?.is_empty());
    assert_eq!(
        store.change_cursor()?,
        cursor,
        "A rolled-back transcript leaked into the event feed"
    );
    store
        .connection
        .execute_batch("DROP TRIGGER reject_transcript_metadata")?;
    let message = store.ingest_segment(&input)?.unwrap();
    assert_eq!(store.segment_for_message(message.id)?.id, input.id);
    assert!(store.ingest_segment(&input)?.is_none());
    assert_eq!(store.utterances()?.len(), 1);
    Ok(())
}

#[test]
fn saved_ranges_link_to_transcripts_but_deleting_the_annotation_preserves_speech_and_overlap()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(&directory.path().join("coupled.sqlite"))?;
    store.save(&Note {
        span: Span {
            from: 500,
            to: 4000,
        },
        label: "Topic".into(),
        body: "Context".into(),
    })?;
    let mine = segment(1000, 3000, "microphone");
    let theirs = segment(2000, 4000, "system audio");
    let me = store.ingest_segment(&mine)?.unwrap();
    let them = store.ingest_segment(&theirs)?.unwrap();
    assert_eq!(me.speaker, "Me");
    assert_eq!(them.speaker, "Them");
    assert_eq!(me.text, "Saved words");
    assert_eq!(
        store
            .recorded_activity()?
            .iter()
            .map(|(span, state)| (span.from, span.to, *state))
            .collect::<Vec<_>>(),
        [(1000, 2000, 1), (2000, 3000, 3), (3000, 4000, 2)]
    );
    let links: i64 =
        store
            .connection
            .query_row("SELECT COUNT(*) FROM span_messages", [], |row| row.get(0))?;
    assert_eq!(links, 2);
    store.connection.execute("DELETE FROM notes", [])?;
    assert_eq!(store.utterances()?.len(), 2);
    assert_eq!(store.utterance_ends()?.len(), 2);
    assert_eq!(store.segment_for_message(them.id)?.source, theirs.source);
    let links: i64 =
        store
            .connection
            .query_row("SELECT COUNT(*) FROM span_messages", [], |row| row.get(0))?;
    assert_eq!(links, 0);
    Ok(())
}
