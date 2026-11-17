use super::*;
use std::io::Cursor;
fn wav(path: &Path) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..32000 {
        writer.write_sample(8000_i16)?;
    }
    writer.finalize()?;
    Ok(())
}
fn request(file: PathBuf) -> Request {
    Request {
        file,
        start: DateTime::parse_from_rfc3339("2026-11-16T16:00:00+01:00")
            .unwrap()
            .with_timezone(&Utc),
        start_source: "test".into(),
        from: None,
        to: None,
        source: "microphone".into(),
        language: "en".into(),
        replace: false,
        transcript_json: None,
    }
}

#[test]
fn opus_import_decodes_for_recognition_and_keeps_original_file_identity() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let file = directory
        .path()
        .join("2026-11-16_15-00-00-microphone-test.opus");
    let mut writer = crate::audio_archive::OpusWriter::new(std::fs::File::create(&file)?)?;
    let pcm: Vec<u8> = (0..32_000)
        .flat_map(|i| (((i as f32 / 9.).sin() * 8_000.) as i16).to_le_bytes())
        .collect();
    writer.write_pcm(&pcm)?;
    writer.finish()?;
    let original = std::fs::read(&file)?;
    assert_eq!(
        detected_start(&file)?.unwrap().0.to_rfc3339(),
        "2026-11-16T15:00:00+00:00"
    );
    let db = directory.path().join("worklog.sqlite");
    let request = request(file.clone());
    let report = import_with(&request, &db, |normalized, from, to| {
        assert_ne!(normalized.file, file);
        assert_eq!(hound::WavReader::open(&normalized.file)?.duration(), 32_000);
        assert_eq!(to - from, 2_000);
        passages(normalized, from, to)
    })?;
    assert_eq!(report.status, "imported");
    let second = import_with(&request, &db, |_, _, _| {
        panic!("Repeated Opus import ran recognition")
    })?;
    assert_eq!(second.status, "already_imported");
    assert_eq!(std::fs::read(&file)?, original);
    let store = crate::Store::open(&db)?;
    let stored: String =
        store
            .connection
            .query_row("SELECT file_path FROM audio_imports", [], |row| row.get(0))?;
    assert_eq!(stored, file.to_string_lossy());
    Ok(())
}
fn passages(_: &Request, from: i64, to: i64) -> Result<Vec<Passage>> {
    Ok(vec![Passage {
        from_ms: from,
        to_ms: to,
        text: "Fresh recognized speech".into(),
    }])
}
#[test]
fn start_is_explicit_embedded_or_worklog_utc_but_never_file_mtime() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let known = dir
        .path()
        .join("2026-11-16_15-00-00-microphone-recording.wav");
    wav(&known)?;
    let found = detected_start(&known)?.unwrap();
    assert_eq!(found.0.to_rfc3339(), "2026-11-16T15:00:00+00:00");
    let unknown = dir.path().join("meeting.wav");
    wav(&unknown)?;
    assert!(detected_start(&unknown)?.is_none());
    let mut input = Cursor::new(b"2026-11-16T16:00:00+01:00\n");
    let mut prompt = vec![];
    let answered = resolve_start(None, &unknown, true, &mut input, &mut prompt)?;
    assert_eq!(answered.0, found.0);
    assert!(String::from_utf8(prompt)?.contains("timezone"));
    assert!(resolve_start(None, &unknown, false, &mut Cursor::new([]), &mut vec![]).is_err());
    assert!(
        resolve_start(
            None,
            &unknown,
            true,
            &mut Cursor::new(b"yesterday\n"),
            &mut vec![]
        )
        .is_err()
    );
    let override_time = found.0 + chrono::Duration::hours(2);
    assert_eq!(
        resolve_start(
            Some(override_time),
            &known,
            false,
            &mut Cursor::new([]),
            &mut vec![]
        )?
        .0,
        override_time
    );
    // ICRD with an explicit timezone is stronger evidence than the filename.
    let text = b"2026-11-16T12:00:00Z\0";
    let mut info = b"INFOICRD".to_vec();
    info.extend((text.len() as u32).to_le_bytes());
    info.extend(text);
    if text.len() % 2 != 0 {
        info.push(0);
    }
    let mut contents = std::fs::read(&known)?;
    contents.extend(b"LIST");
    contents.extend((info.len() as u32).to_le_bytes());
    contents.extend(info);
    let length = (contents.len() - 8) as u32;
    contents[4..8].copy_from_slice(&length.to_le_bytes());
    std::fs::write(&known, contents)?;
    assert_eq!(
        detected_start(&known)?.unwrap().0.to_rfc3339(),
        "2026-11-16T12:00:00+00:00"
    );
    Ok(())
}
#[test]
fn repeated_import_is_deterministic_even_when_recognizer_is_not() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("meeting.wav");
    wav(&file)?;
    let db = dir.path().join("worklog.sqlite");
    let req = request(file);
    let first = import_with(&req, &db, passages)?;
    assert_eq!(first.status, "imported");
    assert_eq!(first.messages, 1);
    assert!(first.backup.unwrap().is_file());
    let second = import_with(&req, &db, |_, _, _| {
        panic!("Duplicate import invoked recognition")
    })?;
    assert_eq!(second.status, "already_imported");
    assert_eq!(second.import_id, first.import_id);
    let store = crate::Store::open_view(&db)?;
    let rows = store.utterances()?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].speaker, "Me");
    let segment = store.segment_for_message(rows[0].id)?;
    assert_eq!(segment.start, req.start);
    assert_eq!(segment.end, req.start + chrono::Duration::seconds(2));
    Ok(())
}
#[test]
fn replacement_backs_up_old_speech_preserves_other_sources_and_never_reuses_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("meeting.wav");
    wav(&file)?;
    let db = dir.path().join("worklog.sqlite");
    let mut req = request(file);
    let store = crate::Store::open(&db)?;
    let source = |name: &str, text: &str| crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: name.into(),
        start: req.start,
        end: req.start + chrono::Duration::seconds(2),
        text: text.into(),
    };
    let old = store
        .ingest_segment(&source("microphone", "Old words"))?
        .unwrap();
    let them = store
        .ingest_segment(&source("system audio", "Other person"))?
        .unwrap();
    drop(store);
    assert!(import_with(&req, &db, passages).is_err());
    req.replace = true;
    let result = import_with(&req, &db, passages)?;
    assert_eq!(result.replaced, 1);
    let store = crate::Store::open_view(&db)?;
    let rows = store.utterances()?;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.id == them.id));
    assert!(
        rows.iter()
            .any(|r| r.id > them.id && r.text == "Fresh recognized speech")
    );
    assert!(!rows.iter().any(|r| r.id == old.id));
    let backup = crate::Store::open_view(&result.backup.unwrap())?;
    assert!(
        backup
            .utterances()?
            .iter()
            .any(|row| row.text == "Old words")
    );
    Ok(())
}
#[test]
fn linked_annotations_empty_asr_and_bad_timestamps_never_delete_existing_speech() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("meeting.wav");
    wav(&file)?;
    let db = dir.path().join("worklog.sqlite");
    let mut req = request(file);
    req.replace = true;
    let old = crate::model::Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: req.start,
        end: req.start + chrono::Duration::seconds(2),
        text: "Keep me".into(),
    };
    let store = crate::Store::open(&db)?;
    let row = store.ingest_segment(&old)?.unwrap();
    assert!(import_with(&req, &db, |_, _, _| Ok(vec![])).is_err());
    assert!(
        import_with(&req, &db, |_, from, to| Ok(vec![Passage {
            from_ms: from - 1,
            to_ms: to,
            text: "bad".into()
        }]))
        .is_err()
    );
    store.reply(row.id, "Important comment")?;
    assert!(import_with(&req, &db, passages).is_err());
    assert_eq!(store.utterances()?[0].text, "Keep me");
    assert_eq!(store.replies(row.id)?, ["Important comment"]);
    Ok(())
}
#[test]
fn changed_audio_and_invalid_intervals_abort_before_transcript_mutation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("meeting.wav");
    wav(&file)?;
    let db = dir.path().join("worklog.sqlite");
    let mut req = request(file.clone());
    let result = import_with(&req, &db, |r, from, to| {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&r.file)?
            .write_all(b"changed")?;
        passages(r, from, to)
    });
    assert!(result.is_err());
    assert!(crate::Store::open_view(&db)?.utterances()?.is_empty());
    req.from = Some(req.start + chrono::Duration::hours(1));
    assert!(import_with(&req, &db, passages).is_err());
    Ok(())
}
