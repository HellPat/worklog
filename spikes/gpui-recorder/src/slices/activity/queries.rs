//! Slice-owned storage mapping. The host owns the connection and transactions.
use crate::*;
use rusqlite::params;
impl Store {
    pub fn activity_display_for_day(
        &self,
        day: chrono::NaiveDate,
    ) -> Result<Vec<activity::ActivityEntry>> {
        self.load_activity_day(day, true)
    }
    pub fn activity_details(
        &self,
        entries: &[activity::ActivityEntry],
    ) -> Result<Vec<activity::ActivityEntry>> {
        entries
            .iter()
            .map(|entry| {
                let payload = activity_compression::load(&self.connection, &entry.event.event_id)?;
                Ok(activity::ActivityEntry {
                    id: entry.id,
                    event: std::sync::Arc::new(serde_json::from_str(&payload)?),
                })
            })
            .collect()
    }
    pub fn display_activity(&self, event_id: &str) -> Result<activity::ActivityEntry> {
        let id = self.connection.query_row(
            "SELECT id FROM activity_events WHERE event_id=?1",
            [event_id],
            |r| r.get(0),
        )?;
        let payload = activity_compression::load(&self.connection, event_id)?;
        let event: activity::ActivityPayload = serde_json::from_str(&payload)?;
        Ok(activity::ActivityEntry {
            id,
            event: std::sync::Arc::new(event.display()),
        })
    }
    pub fn ingest_activity(
        &self,
        event: activity::ActivityPayload,
    ) -> Result<Option<activity::ActivityEntry>> {
        let payload = serde_json::to_string(&event)?;
        let packed = {
            let mut codec = self.activity_codec.borrow_mut();
            codec.maybe_train(&self.connection)?;
            codec.encode(&payload)?
        };
        let changed=self.connection.execute("INSERT OR IGNORE INTO activity_events(event_id,time,application,action,payload,payload_zstd,payload_bytes,dictionary_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![event.event_id,event.time,event.application,event.action,packed.summary,packed.bytes,packed.original_bytes,packed.dictionary_id])?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(activity::ActivityEntry {
            id: self.connection.last_insert_rowid(),
            event: std::sync::Arc::new(event),
        }))
    }
    pub fn activity_for_day(&self, day: chrono::NaiveDate) -> Result<Vec<activity::ActivityEntry>> {
        self.load_activity_day(day, false)
    }
    pub(crate) fn load_activity_day(
        &self,
        day: chrono::NaiveDate,
        display: bool,
    ) -> Result<Vec<activity::ActivityEntry>> {
        let now = chrono::Utc::now().timestamp_millis();
        let start = day_time_span(day, now).from;
        let end = day
            .succ_opt()
            .map(|next| day_time_span(next, now).from)
            .unwrap_or(start + 86_400_000);
        let rows=self.connection.prepare("SELECT id,event_id FROM activity_events WHERE time>=?1 AND time<?2 ORDER BY time,id")?
            .query_map(params![start,end],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, event_id)| {
                let payload = activity_compression::load(&self.connection, &event_id)?;
                let event: activity::ActivityPayload = serde_json::from_str(&payload)?;
                Ok(activity::ActivityEntry {
                    id,
                    event: std::sync::Arc::new(if display { event.display() } else { event }),
                })
            })
            .collect()
    }
}
