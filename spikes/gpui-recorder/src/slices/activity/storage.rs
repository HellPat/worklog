//! Lossless payload compression. SQL keeps only the fields needed by the cursor feed.
//! Each Zstandard frame is independent; its dictionary lives in the same database.
#[cfg(test)]
#[path = "../../../tests/unit/compression_failures.rs"]
mod failure_contracts;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

const TRAIN_ROWS: usize = 256;
const SAMPLE_LIMIT: usize = 2048;
const SAMPLE_BYTES: usize = 16 * 1024 * 1024;
const DICTIONARY_BYTES: usize = 64 * 1024;
const LEVEL: i32 = 6;

pub struct Codec {
    dictionary_id: Option<i64>,
    compressor: zstd::bulk::Compressor<'static>,
    until_training: usize,
}

pub struct Encoded {
    pub summary: String,
    pub bytes: Vec<u8>,
    pub original_bytes: i64,
    pub dictionary_id: Option<i64>,
}

impl Codec {
    pub fn read_only() -> Result<Self> {
        Ok(Self {
            dictionary_id: None,
            compressor: zstd::bulk::Compressor::new(LEVEL)?,
            until_training: 0,
        })
    }

    pub fn open(connection: &Connection) -> Result<Self> {
        let dictionary: Option<(i64, Vec<u8>)> = connection.query_row(
            "SELECT id,dictionary FROM activity_compression_dictionaries ORDER BY id DESC LIMIT 1", [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let (dictionary_id, compressor) = match dictionary {
            Some((id, bytes)) => (
                Some(id),
                zstd::bulk::Compressor::with_dictionary(LEVEL, &bytes)?,
            ),
            None => (None, zstd::bulk::Compressor::new(LEVEL)?),
        };
        let mut result = Self {
            dictionary_id,
            compressor,
            until_training: 0,
        };
        result.maybe_train(connection)?;
        result.backfill(connection)?;
        Ok(result)
    }

    pub fn maybe_train(&mut self, connection: &Connection) -> Result<()> {
        self.maybe_train_with(connection, |samples, size| {
            zstd::dict::from_samples(samples, size)
        })
    }
    fn maybe_train_with(
        &mut self,
        connection: &Connection,
        train: impl FnOnce(&[Vec<u8>], usize) -> std::io::Result<Vec<u8>>,
    ) -> Result<()> {
        if self.dictionary_id.is_some() {
            return Ok(());
        }
        if self.until_training > 0 {
            self.until_training -= 1;
            return Ok(());
        }
        self.until_training = TRAIN_ROWS;
        let count: i64 =
            connection.query_row("SELECT count(*) FROM activity_events", [], |r| r.get(0))?;
        if count < TRAIN_ROWS as i64 {
            return Ok(());
        }
        let ids = connection
            .prepare("SELECT event_id FROM activity_events ORDER BY id LIMIT ?1")?
            .query_map([SAMPLE_LIMIT as i64], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut samples = Vec::new();
        let mut sample_bytes = 0;
        for id in ids {
            let payload = load(connection, &id)?;
            sample_bytes += payload.len();
            samples.push(payload.into_bytes());
            if sample_bytes >= SAMPLE_BYTES {
                break;
            }
        }
        // Tiny or repetitive samples can be unsuitable for training. Plain Zstd
        // remains lossless and useful; try again after more activity arrives.
        if sample_bytes < DICTIONARY_BYTES * 8 {
            return Ok(());
        }
        let Ok(dictionary) = train(&samples, DICTIONARY_BYTES) else {
            return Ok(());
        };
        let mut compressor = zstd::bulk::Compressor::with_dictionary(LEVEL, &dictionary)?;
        compressor.include_checksum(true)?;
        connection.execute(
            "INSERT INTO activity_compression_dictionaries(dictionary) VALUES(?1)",
            [&dictionary],
        )?;
        self.dictionary_id = Some(connection.last_insert_rowid());
        self.compressor = compressor;
        Ok(())
    }

    pub fn encode(&mut self, payload: &str) -> Result<Encoded> {
        let value: Value = serde_json::from_str(payload)?;
        let mut summary = serde_json::Map::new();
        // Preserve missing-vs-null semantics in cursor responses.
        for key in ["target", "window", "url"] {
            if let Some(value) = value.get(key) {
                summary.insert(key.into(), value.clone());
            }
        }
        self.compressor.include_checksum(true)?;
        let bytes = self.compressor.compress(payload.as_bytes())?;
        Ok(Encoded {
            summary: serde_json::to_string(&summary)?,
            bytes,
            original_bytes: i64::try_from(payload.len())?,
            dictionary_id: self.dictionary_id,
        })
    }

    fn backfill(&mut self, connection: &Connection) -> Result<()> {
        // Bounded transactions permit recording and cursor reads between batches.
        loop {
            let rows = connection.prepare("SELECT id,payload FROM activity_events WHERE payload_zstd IS NULL ORDER BY id LIMIT 128")?
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.is_empty() {
                break;
            }
            let encoded = rows
                .into_iter()
                .map(|(id, raw)| {
                    let encoded = self.encode(&raw)?;
                    // Never replace a historical raw value without verifying it first.
                    let decoded = decode(
                        connection,
                        &encoded.bytes,
                        encoded.original_bytes,
                        encoded.dictionary_id,
                    )?;
                    ensure!(decoded == raw, "Activity compression roundtrip mismatch");
                    Ok((id, raw, encoded))
                })
                .collect::<Result<Vec<_>>>()?;
            let tx = connection.unchecked_transaction()?;
            for (id, raw, packed) in encoded {
                tx.execute("UPDATE activity_events SET payload=?1,payload_zstd=?2,payload_bytes=?3,dictionary_id=?4 WHERE id=?5 AND payload_zstd IS NULL AND payload=?6",
                    params![packed.summary,packed.bytes,packed.original_bytes,packed.dictionary_id,id,raw])?;
            }
            tx.commit()?;
        }
        Ok(())
    }
}

fn decode(
    connection: &Connection,
    bytes: &[u8],
    original_bytes: i64,
    dictionary_id: Option<i64>,
) -> Result<String> {
    let size = usize::try_from(original_bytes).context("Invalid activity payload size")?;
    let raw = if let Some(id) = dictionary_id {
        let dictionary: Vec<u8> = connection
            .query_row(
                "SELECT dictionary FROM activity_compression_dictionaries WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .context("Activity compression dictionary is missing")?;
        zstd::bulk::Decompressor::with_dictionary(&dictionary)?.decompress(bytes, size)?
    } else {
        zstd::bulk::decompress(bytes, size)?
    };
    ensure!(raw.len() == size, "Activity payload length mismatch");
    Ok(String::from_utf8(raw)?)
}

pub fn load(connection: &Connection, event_id: &str) -> Result<String> {
    // Headless reads also support databases that the new app has not upgraded yet.
    let upgraded: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('activity_events') WHERE name='payload_zstd')", [], |r| r.get(0))?;
    if !upgraded {
        return Ok(connection.query_row(
            "SELECT payload FROM activity_events WHERE event_id=?1",
            [event_id],
            |r| r.get(0),
        )?);
    }
    let (raw, packed, size, dictionary): (String, Option<Vec<u8>>, Option<i64>, Option<i64>) = connection.query_row(
        "SELECT payload,payload_zstd,payload_bytes,dictionary_id FROM activity_events WHERE event_id=?1", [event_id],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    )?;
    match packed {
        Some(bytes) => decode(
            connection,
            &bytes,
            size.context("Activity payload size is missing")?,
            dictionary,
        ),
        None => Ok(raw),
    }
}
