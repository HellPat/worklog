//! Offline audio import. Recognition may vary; file identity and persistence do not.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Passage {
    pub from_ms: i64,
    pub to_ms: i64,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub file: PathBuf,
    pub start: DateTime<Utc>,
    pub start_source: String,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub source: String,
    pub language: String,
    pub replace: bool,
    pub transcript_json: Option<PathBuf>,
}
#[derive(Debug, Serialize)]
pub struct Report {
    pub status: String,
    pub import_id: String,
    pub audio_start: DateTime<Utc>,
    pub start_source: String,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub messages: usize,
    pub replaced: usize,
    pub backup: Option<PathBuf>,
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.trim())
        .ok()
        .map(|time| time.with_timezone(&Utc))
}
/// Worklog filenames are UTC. File modification/creation time is not recording time.
pub fn detected_start(path: &Path) -> Result<Option<(DateTime<Utc>, String)>> {
    let mut file = File::open(path)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if &header[..4] == b"RIFF" && &header[8..] == b"WAVE" {
        loop {
            let mut chunk = [0; 8];
            if file.read_exact(&mut chunk).is_err() {
                break;
            }
            let size = u32::from_le_bytes(chunk[4..8].try_into()?) as u64;
            if &chunk[..4] == b"LIST" && size <= 1024 * 1024 {
                let mut data = vec![0; size as usize];
                file.read_exact(&mut data)?;
                if data.starts_with(b"INFO") {
                    let mut pos = 4;
                    while pos + 8 <= data.len() {
                        let count = u32::from_le_bytes(data[pos + 4..pos + 8].try_into()?) as usize;
                        let Some(end) = pos.checked_add(8).and_then(|v| v.checked_add(count))
                        else {
                            break;
                        };
                        if end > data.len() {
                            break;
                        }
                        if &data[pos..pos + 4] == b"ICRD" {
                            let text = String::from_utf8_lossy(&data[pos + 8..end]);
                            if let Some(time) = parse_time(text.trim_end_matches('\0')) {
                                return Ok(Some((time, "WAV ICRD metadata".into())));
                            }
                        }
                        pos = end + (count % 2);
                    }
                }
                if size % 2 != 0 {
                    file.seek(SeekFrom::Current(1))?;
                }
            } else {
                file.seek(SeekFrom::Current((size + size % 2) as i64))?;
            }
        }
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let recognized = name.contains("-microphone-") || name.contains("-system-audio-");
    if recognized
        && let Some(prefix) = name.get(..19)
        && let Ok(time) = NaiveDateTime::parse_from_str(prefix, "%Y-%m-%d_%H-%M-%S")
    {
        return Ok(Some((time.and_utc(), "Worklog filename (UTC)".into())));
    }
    Ok(None)
}
pub fn resolve_start(
    explicit: Option<DateTime<Utc>>,
    path: &Path,
    interactive: bool,
    input: &mut impl BufRead,
    prompt: &mut impl Write,
) -> Result<(DateTime<Utc>, String)> {
    if let Some(time) = explicit {
        return Ok((time, "--start".into()));
    }
    if let Some(found) = detected_start(path)? {
        return Ok(found);
    }
    ensure!(
        interactive,
        "Recording start is unknown. Pass --start with an RFC3339 timestamp, for example 2026-11-16T16:00:00+01:00. File modification time is not used."
    );
    write!(
        prompt,
        "Recording start (RFC3339, including timezone, e.g. 2026-11-16T16:00:00+01:00): "
    )?;
    prompt.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok((
        parse_time(&answer).context("Invalid recording start; pass --start with a timezone")?,
        "interactive answer".into(),
    ))
}
fn hash(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn identity(hash: &str, start: i64, from: i64, to: i64, source: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!(
            "worklog-import-v1\n{hash}\n{start}\n{from}\n{to}\n{source}"
        ))
    )
}
fn backup(store: &crate::Store) -> Result<PathBuf> {
    let directory = store
        .path
        .parent()
        .context("Database has no parent")?
        .join("backups");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!(
        "before-audio-import-{}-{}.sqlite",
        Utc::now().format("%Y%m%dT%H%M%SZ"),
        uuid::Uuid::new_v4()
    ));
    store
        .connection
        .execute("VACUUM main INTO ?1", [path.to_string_lossy().as_ref()])?;
    Ok(path)
}
fn overlaps(
    connection: &rusqlite::Connection,
    from: i64,
    to: i64,
    source: &str,
) -> Result<Vec<i64>> {
    Ok(connection.prepare("SELECT u.id FROM utterances u JOIN transcript_audio a ON a.utterance_id=u.id WHERE a.source=?1 AND u.time<?3 AND a.\"end\">?2 ORDER BY u.id")?
        .query_map(params![source,from,to],|row|row.get(0))?.collect::<rusqlite::Result<_>>()?)
}
fn has_references(connection: &rusqlite::Connection, ids: &[i64]) -> Result<bool> {
    for id in ids {
        let referenced:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM replies WHERE utterance=?1) OR EXISTS(SELECT 1 FROM span_messages WHERE message_id=?1) OR EXISTS(SELECT 1 FROM timeline_entries WHERE utterance_id=?1)",[id],|row|row.get(0))?;
        if referenced {
            return Ok(true);
        }
    }
    Ok(false)
}
/// Runner is an injected boundary. Canned tests exercise the real transaction and file handling.
pub fn import_with(
    request: &Request,
    db: &Path,
    recognize: impl FnOnce(&Request, i64, i64) -> Result<Vec<Passage>>,
) -> Result<Report> {
    ensure!(
        matches!(request.source.as_str(), "microphone" | "system audio"),
        "Unknown audio source"
    );
    let file_metadata = std::fs::metadata(&request.file)?;
    let prepared = crate::audio_archive::prepare_wav(&request.file)?;
    let reader =
        hound::WavReader::open(prepared.path()).context("Import expects WAV or Ogg Opus audio")?;
    ensure!(
        reader.spec().channels > 0 && reader.spec().sample_rate > 0,
        "Invalid WAV format"
    );
    let start = request.start.timestamp_millis();
    let duration = i64::from(reader.duration()) * 1000 / i64::from(reader.spec().sample_rate);
    ensure!(duration > 0, "Audio file is empty");
    let end = start
        .checked_add(duration)
        .context("Audio end is out of range")?;
    let from = request
        .from
        .map_or(start, |time| time.timestamp_millis())
        .max(start);
    let to = request
        .to
        .map_or(end, |time| time.timestamp_millis())
        .min(end);
    ensure!(from < to, "Requested interval has no recorded audio");
    let audio_hash = hash(&request.file)?;
    let import_id = identity(&audio_hash, start, from, to, &request.source);
    let store = crate::Store::open(db)?;
    store
        .connection
        .busy_timeout(std::time::Duration::from_secs(10))?;
    let prior: Option<i64> = store
        .connection
        .query_row(
            "SELECT message_count FROM audio_imports WHERE id=?1",
            [&import_id],
            |row| row.get(0),
        )
        .optional()?;
    let report = |status: &str, messages, replaced, backup| Report {
        status: status.into(),
        import_id: import_id.clone(),
        audio_start: request.start,
        start_source: request.start_source.clone(),
        from: DateTime::from_timestamp_millis(from).unwrap_or_default(),
        to: DateTime::from_timestamp_millis(to).unwrap_or_default(),
        messages,
        replaced,
        backup,
    };
    if let Some(count) = prior
        && !request.replace
    {
        return Ok(report(
            "already_imported",
            usize::try_from(count).context("Invalid import count")?,
            0,
            None,
        ));
    }
    let existing = overlaps(&store.connection, from, to, &request.source)?;
    ensure!(
        existing.is_empty() || request.replace,
        "This interval already contains transcript. Use --replace to replace it; a database backup is made first."
    );
    ensure!(
        !has_references(&store.connection, &existing)?,
        "Existing messages have comments or saved-span links; automatic replacement is refused"
    );
    for id in &existing {
        let (a,b):(i64,i64)=store.connection.query_row("SELECT u.time,a.\"end\" FROM utterances u JOIN transcript_audio a ON a.utterance_id=u.id WHERE u.id=?1",[id],|row|Ok((row.get(0)?,row.get(1)?)))?;
        ensure!(
            a >= from && b <= to,
            "An existing message crosses the import boundary; widen the interval before replacing"
        );
    }
    let mut normalized = request.clone();
    normalized.file = prepared.path().to_owned();
    let passages = recognize(&normalized, from, to)?;
    ensure!(
        !passages.is_empty(),
        "No usable speech was recognized; database transcript was not changed"
    );
    let mut previous = from;
    for p in &passages {
        ensure!(
            !p.text.trim().is_empty()
                && p.from_ms >= from
                && p.to_ms <= to
                && p.to_ms > p.from_ms
                && p.from_ms >= previous,
            "Invalid or unsorted transcript timestamps"
        );
        previous = p.from_ms;
    }
    let after = std::fs::metadata(&request.file)?;
    ensure!(
        file_metadata.len() == after.len()
            && file_metadata.modified()? == after.modified()?
            && audio_hash == hash(&request.file)?,
        "Audio changed during recognition; stop recording before importing"
    );
    let backup = backup(&store)?;
    let tx = store.connection.unchecked_transaction()?;
    ensure!(
        overlaps(&tx, from, to, &request.source)? == existing && !has_references(&tx, &existing)?,
        "Transcript changed during recognition; retry the import"
    );
    // Never reuse a deleted public message ID, even though SQLite uses ROWID.
    let next: i64 = tx.query_row("SELECT coalesce(max(id),0)+1 FROM utterances", [], |row| {
        row.get(0)
    })?;
    for id in &existing {
        tx.execute("DELETE FROM utterances WHERE id=?1", [id])?;
    }
    let imported = Utc::now().timestamp_millis();
    for (index, p) in passages.iter().enumerate() {
        let id = next
            .checked_add(index as i64)
            .context("Message ID overflow")?;
        tx.execute(
            "INSERT INTO utterances(id,time,speaker,text) VALUES(?1,?2,?3,?4)",
            params![
                id,
                p.from_ms,
                if request.source == "microphone" {
                    "Me"
                } else {
                    "Them"
                },
                p.text.trim()
            ],
        )?;
        tx.execute("INSERT INTO transcript_audio(id,utterance_id,\"end\",source,received_at) VALUES(?1,?2,?3,?4,?5)",params![uuid::Uuid::new_v4().to_string(),id,p.to_ms,request.source,imported])?;
        tx.execute("INSERT OR IGNORE INTO span_messages SELECT id,?1 FROM notes WHERE ?2 BETWEEN start AND end",params![id,p.from_ms])?;
    }
    tx.execute(
        "DELETE FROM audio_imports WHERE source=?1 AND range_start<?3 AND range_end>?2 AND id<>?4",
        params![request.source, from, to, import_id],
    )?;
    tx.execute("INSERT INTO audio_imports(id,audio_sha256,file_path,audio_start,range_start,range_end,source,engine,imported_at,message_count) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(id) DO UPDATE SET imported_at=excluded.imported_at,message_count=excluded.message_count,engine=excluded.engine",params![import_id,audio_hash,request.file.to_string_lossy(),start,from,to,request.source,if request.transcript_json.is_some(){"reviewed transcript JSON"}else{"whisper"},imported,passages.len() as i64])?;
    for index in 0..passages.len() {
        tx.execute(
            "INSERT INTO audio_import_messages(import_id,message_id) VALUES(?1,?2)",
            params![import_id, next + index as i64],
        )?;
    }
    tx.commit()?;
    Ok(report(
        "imported",
        passages.len(),
        existing.len(),
        Some(backup),
    ))
}

pub fn recognize(request: &Request, from: i64, to: i64) -> Result<Vec<Passage>> {
    if let Some(path) = &request.transcript_json {
        return Ok(serde_json::from_slice(&std::fs::read(path)?)?);
    }
    let temporary = tempfile::tempdir()?;
    let model = if let Some(path) = std::env::var_os("WORKLOG_WHISPER_MODEL") {
        PathBuf::from(path)
    } else {
        PathBuf::from(std::env::var_os("HOME").context("HOME missing")?)
            .join("Library/Application Support/team-up/models/ggml-large-v3-turbo-q5_0.bin")
    };
    ensure!(
        model.is_file(),
        "Install Worklog's Whisper model before importing audio"
    );
    let executable = std::env::var_os("WORKLOG_WHISPER_BIN")
        .unwrap_or_else(|| "/opt/homebrew/bin/whisper-cli".into());
    let mut reader = hound::WavReader::open(&request.file)?;
    let spec = reader.spec();
    let mut result = vec![];
    let mut cursor = from;
    while cursor < to {
        let end = (cursor + 300_000).min(to);
        let frame =
            (cursor - request.start.timestamp_millis()) as u64 * u64::from(spec.sample_rate) / 1000;
        reader.seek(
            frame
                .try_into()
                .context("WAV offset exceeds supported range")?,
        )?;
        let count = ((end - cursor) as u64 * u64::from(spec.sample_rate) / 1000
            * u64::from(spec.channels)) as usize;
        let samples: Vec<f32> = if spec.sample_format == hound::SampleFormat::Float {
            reader
                .samples::<f32>()
                .take(count)
                .collect::<std::result::Result<_, _>>()?
        } else {
            reader
                .samples::<i32>()
                .take(count)
                .map(|value| {
                    value.map(|v| v as f32 / 2_f32.powi(i32::from(spec.bits_per_sample) - 1))
                })
                .collect::<std::result::Result<_, _>>()?
        };
        let mut resampler =
            crate::local_audio::Resampler::new(spec.sample_rate, usize::from(spec.channels));
        let pcm = resampler.convert(&samples);
        let input = temporary.path().join("chunk.wav");
        let mut wav = hound::WavWriter::create(
            &input,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for bytes in pcm.chunks_exact(2) {
            wav.write_sample(i16::from_le_bytes([bytes[0], bytes[1]]))?;
        }
        wav.finalize()?;
        let prefix = temporary.path().join("recognized");
        eprintln!(
            "Transcribing {}–{}",
            DateTime::from_timestamp_millis(cursor).unwrap_or_default(),
            DateTime::from_timestamp_millis(end).unwrap_or_default()
        );
        let output = Command::new(&executable)
            .arg("-m")
            .arg(&model)
            .arg("-f")
            .arg(&input)
            .args([
                "-l",
                &request.language,
                "-ojf",
                "-np",
                "-mc",
                "0",
                "-bs",
                "1",
                "-bo",
                "1",
                "-sns",
                "-of",
            ])
            .arg(&prefix)
            .output()
            .context("Could not start local Whisper")?;
        ensure!(
            output.status.success(),
            "Whisper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(prefix.with_extension("json"))?)?;
        for entry in json["transcription"]
            .as_array()
            .context("Whisper returned no timestamped transcript")?
        {
            let a = entry["offsets"]["from"]
                .as_i64()
                .context("Missing transcript start")?;
            let b = entry["offsets"]["to"]
                .as_i64()
                .context("Missing transcript end")?;
            let text = entry["text"]
                .as_str()
                .context("Missing transcript text")?
                .trim();
            ensure!(
                a >= 0 && b > a && b <= (end - cursor) + 1000,
                "Whisper returned invalid offsets"
            );
            if text.is_empty() {
                continue;
            }
            let first = (a as usize * 32).min(pcm.len());
            let last = (b as usize * 32).min(pcm.len());
            let energy: f64 = pcm[first..last]
                .chunks_exact(2)
                .map(|x| f64::from(i16::from_le_bytes([x[0], x[1]])).powi(2))
                .sum();
            let rms = (energy / ((last - first) / 2).max(1) as f64).sqrt() / 32768.;
            if rms < 0.0012 {
                continue;
            }
            // Token confidence rejects common decoder guesses during background noise.
            if let Some(tokens) = entry["tokens"].as_array() {
                let scores: Vec<f64> = tokens
                    .iter()
                    .filter(|t| t["id"].as_u64().is_some_and(|id| id < 50257))
                    .filter_map(|t| t["p"].as_f64())
                    .collect();
                if !scores.is_empty()
                    && scores.iter().map(|p| p.max(1e-9).ln()).sum::<f64>() / (scores.len() as f64)
                        < -1.5
                {
                    continue;
                }
            }
            result.push(Passage {
                from_ms: cursor + a,
                to_ms: (cursor + b).min(to),
                text: text.into(),
            });
        }
        cursor = end;
    }
    Ok(result)
}

#[cfg(test)]
#[path = "../../../tests/unit/audio_import.rs"]
mod tests;
