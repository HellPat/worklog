use super::*;

fn database(bytes: usize) -> Result<Connection> {
    let database = Connection::open_in_memory()?;
    database.execute_batch("CREATE TABLE activity_events(id INTEGER PRIMARY KEY,event_id TEXT UNIQUE,payload TEXT,payload_zstd BLOB,payload_bytes INTEGER,dictionary_id INTEGER); CREATE TABLE activity_compression_dictionaries(id INTEGER PRIMARY KEY,dictionary BLOB);")?;
    let payload =
        serde_json::json!({"target":"Window","metadata":{"raw":"x".repeat(bytes)}}).to_string();
    let tx = database.unchecked_transaction()?;
    for index in 0..TRAIN_ROWS {
        tx.execute(
            "INSERT INTO activity_events(event_id,payload) VALUES(?1,?2)",
            params![format!("event-{index}"), payload],
        )?;
    }
    tx.commit()?;
    Ok(database)
}
fn assert_plain_roundtrip(codec: &mut Codec, database: &Connection) -> Result<()> {
    let original=serde_json::json!({"window":"Document","url":null,"metadata":{"text":"Full original data 🐝"}}).to_string();
    let encoded = codec.encode(&original)?;
    assert!(encoded.dictionary_id.is_none());
    assert_eq!(
        decode(
            database,
            &encoded.bytes,
            encoded.original_bytes,
            encoded.dictionary_id
        )?,
        original
    );
    assert_eq!(
        database.query_row(
            "SELECT count(*) FROM activity_compression_dictionaries",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn insufficient_training_bytes_skip_the_trainer_and_keep_plain_frames_lossless() -> Result<()> {
    let database = database(0)?;
    let mut codec = Codec::read_only()?;
    codec.maybe_train_with(&database, |_, _| {
        panic!("Tiny samples must not invoke dictionary training")
    })?;
    assert_plain_roundtrip(&mut codec, &database)?;
    Ok(())
}

#[test]
fn failed_dictionary_training_bounds_its_sample_budget_and_defers_retry_without_losing_payloads()
-> Result<()> {
    let database = database(70_000)?;
    let mut codec = Codec::read_only()?;
    let mut invoked = false;
    codec.maybe_train_with(&database, |samples, bytes| {
        invoked = true;
        assert_eq!(bytes, DICTIONARY_BYTES);
        assert!(
            samples.len() < TRAIN_ROWS,
            "The sample byte cap did not stop loading rows"
        );
        let total: usize = samples.iter().map(Vec::len).sum();
        assert!(total >= SAMPLE_BYTES && total < SAMPLE_BYTES + 71_000);
        Err(std::io::Error::other("Unsuitable dictionary samples"))
    })?;
    assert!(invoked);
    codec.maybe_train_with(&database, |_, _| {
        panic!("Failed training retried before more rows arrived")
    })?;
    assert_plain_roundtrip(&mut codec, &database)?;
    assert!(load(&database, "event-0")?.contains(&"x".repeat(70_000)));
    Ok(())
}

#[test]
fn dictionary_database_failure_does_not_switch_the_codec_to_an_unstored_dictionary() -> Result<()> {
    let database = database(3000)?;
    database.execute_batch("CREATE TEMP TRIGGER reject_dictionary BEFORE INSERT ON activity_compression_dictionaries BEGIN SELECT RAISE(ABORT,'canned dictionary rejection'); END;")?;
    let mut codec = Codec::read_only()?;
    let error = codec
        .maybe_train_with(&database, |_, _| {
            Ok(b"canned raw-content dictionary".repeat(128))
        })
        .unwrap_err();
    assert!(
        error.to_string().contains("canned dictionary rejection"),
        "{error:#}"
    );
    assert_plain_roundtrip(&mut codec, &database)?;
    Ok(())
}

#[test]
fn training_requires_the_full_minimum_sample_size_and_includes_its_exact_boundary() -> Result<()> {
    for total in [128 * 1024, 512 * 1024 - 1, 512 * 1024, 512 * 1024 + 1] {
        let database = database(0)?;
        let tx = database.unchecked_transaction()?;
        for index in 0..TRAIN_ROWS {
            let size = total / TRAIN_ROWS + usize::from(index < total % TRAIN_ROWS);
            let payload = format!("{{\"x\":\"{}\"}}", "x".repeat(size - 8));
            assert_eq!(payload.len(), size);
            tx.execute(
                "UPDATE activity_events SET payload=?1 WHERE id=?2",
                params![payload, (index + 1) as i64],
            )?;
        }
        tx.commit()?;
        let mut codec = Codec::read_only()?;
        let mut trained = false;
        codec.maybe_train_with(&database, |samples, _| {
            trained = true;
            assert_eq!(samples.iter().map(Vec::len).sum::<usize>(), total);
            Err(std::io::Error::other("Canned training rejection"))
        })?;
        assert_eq!(
            trained,
            total >= 512 * 1024,
            "Training threshold for {total} bytes"
        );
        assert_plain_roundtrip(&mut codec, &database)?;
    }
    Ok(())
}

#[test]
fn stored_dictionary_reopens_and_backfills_multiple_batches_without_changing_payloads() -> Result<()>
{
    let database = database(0)?;
    let original = load(&database, "event-0")?;
    let dictionary = b"canned stored window state dictionary".repeat(128);
    database.execute(
        "INSERT INTO activity_compression_dictionaries(id,dictionary) VALUES(1,?1)",
        [&dictionary],
    )?;
    let mut codec = Codec::open(&database)?;
    assert_eq!(codec.dictionary_id, Some(1));
    assert_eq!(database.query_row("SELECT count(*) FROM activity_events WHERE payload_zstd IS NOT NULL AND dictionary_id=1",[],|row|row.get::<_,i64>(0))?,TRAIN_ROWS as i64);
    for index in [0, 127, 128, 255] {
        assert_eq!(load(&database, &format!("event-{index}"))?, original);
    }
    let value =
        serde_json::json!({"target":"new control","metadata":{"text":"Complete new payload 🐝"}})
            .to_string();
    let encoded = codec.encode(&value)?;
    assert_eq!(encoded.dictionary_id, Some(1));
    assert_eq!(
        decode(
            &database,
            &encoded.bytes,
            encoded.original_bytes,
            encoded.dictionary_id
        )?,
        value
    );
    let _reopened = Codec::open(&database)?;
    assert_eq!(load(&database, "event-0")?, original);
    Ok(())
}

#[test]
fn a_missing_cached_dictionary_prevents_backfill_from_overwriting_legacy_raw_payloads() -> Result<()>
{
    let database = database(0)?;
    let original = load(&database, "event-0")?;
    let mut codec = Codec {
        dictionary_id: Some(99),
        compressor: zstd::bulk::Compressor::with_dictionary(LEVEL, b"cached dictionary bytes")?,
        until_training: 0,
    };
    let error = codec.backfill(&database).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Activity compression dictionary is missing"),
        "{error:#}"
    );
    assert_eq!(
        database.query_row(
            "SELECT count(*) FROM activity_events WHERE payload_zstd IS NULL",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        TRAIN_ROWS as i64
    );
    assert_eq!(load(&database, "event-0")?, original);
    Ok(())
}
