//! Slice-owned storage mapping. The host owns the connection and transactions.
use crate::*;
use rusqlite::{OptionalExtension, params};
impl Store {
    pub fn utterances(&self) -> Result<Vec<Utterance>> {
        Ok(self
            .connection
            .prepare("SELECT id,time,speaker,text FROM utterances ORDER BY time")?
            .query_map([], |r| {
                Ok(Utterance {
                    id: r.get(0)?,
                    time: r.get(1)?,
                    speaker: r.get(2)?,
                    text: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn utterance_ends(&self) -> Result<std::collections::BTreeMap<i64, i64>> {
        Ok(self
            .connection
            .prepare("SELECT utterance_id,\"end\" FROM transcript_audio")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn ingest_segment(&self, segment: &model::Segment) -> Result<Option<Utterance>> {
        let from = segment.start.timestamp_millis();
        let to = segment.end.timestamp_millis();
        if segment.text.trim().is_empty() {
            return Ok(None);
        }
        if to <= from {
            bail!("Transcript end must be after its start");
        }
        let tx = self.connection.unchecked_transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_audio WHERE id=?1)",
            [segment.id.to_string()],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(None);
        }
        let speaker = if segment.source == "microphone" {
            "Me"
        } else {
            "Them"
        };
        tx.execute(
            "INSERT INTO utterances(time,speaker,text) VALUES(?1,?2,?3)",
            params![from, speaker, segment.text.trim()],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            r#"INSERT INTO transcript_audio(id,utterance_id,"end",source,received_at) VALUES(?1,?2,?3,?4,?5)"#,
            params![segment.id.to_string(), id, to, segment.source, chrono::Utc::now().timestamp_millis()],
        )?;
        tx.execute("INSERT OR IGNORE INTO span_messages SELECT id,?1 FROM notes WHERE ?2 BETWEEN start AND end", params![id,from])?;
        tx.commit()?;
        Ok(Some(Utterance {
            id,
            time: from,
            speaker: speaker.into(),
            text: segment.text.trim().into(),
        }))
    }
    pub fn recorded_activity(&self) -> Result<Vec<(Span, u8)>> {
        let mut statement = self.connection.prepare(r#"SELECT u.time,a."end",u.speaker FROM transcript_audio a JOIN utterances u ON u.id=a.utterance_id ORDER BY u.time"#)?;
        let spans = statement
            .query_map([], |r| {
                Ok((
                    Span {
                        from: r.get(0)?,
                        to: r.get(1)?,
                    },
                    if r.get::<_, String>(2)? == "Me" { 1 } else { 2 },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(combine_activity(&spans))
    }
    pub fn segment_for_message(&self, id: i64) -> Result<model::Segment> {
        let (uuid,source,start,end,text):(String,String,i64,i64,String)=self.connection.query_row("SELECT a.id,a.source,u.time,a.\"end\",u.text FROM transcript_audio a JOIN utterances u ON u.id=a.utterance_id WHERE u.id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        Ok(model::Segment {
            id: uuid::Uuid::parse_str(&uuid)?,
            source,
            start: chrono::DateTime::from_timestamp_millis(start)
                .ok_or_else(|| anyhow::anyhow!("Invalid segment start"))?,
            end: chrono::DateTime::from_timestamp_millis(end)
                .ok_or_else(|| anyhow::anyhow!("Invalid segment end"))?,
            text,
        })
    }
    pub fn message_for_segment(&self, id: uuid::Uuid) -> Result<Option<Utterance>> {
        Ok(self.connection.query_row("SELECT u.id,u.time,u.speaker,u.text FROM utterances u JOIN transcript_audio a ON a.utterance_id=u.id WHERE a.id=?1",[id.to_string()],|r|Ok(Utterance{id:r.get(0)?,time:r.get(1)?,speaker:r.get(2)?,text:r.get(3)?})).optional()?)
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/transcript_storage.rs"]
mod contracts;
