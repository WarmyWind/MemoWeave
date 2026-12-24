use crate::{Result, Storage, StorageError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxEvent {
    pub event_key: String,
    pub memory_seq: u64,
    pub topic: String,
    pub payload: Value,
}

impl Storage {
    pub fn pending_outbox(&self, consumer: &str, limit: u32) -> Result<Vec<OutboxEvent>> {
        self.pending_outbox_page(consumer, None, None, limit)
    }

    /// A bounded scan of one topic. A caller can advance its scan past events
    /// that remain pending and re-read them on a later pass.
    pub fn pending_outbox_topic(
        &self,
        consumer: &str,
        topic: &str,
        after: Option<&OutboxEvent>,
        limit: u32,
    ) -> Result<Vec<OutboxEvent>> {
        self.pending_outbox_page(consumer, Some(topic), after, limit)
    }

    fn pending_outbox_page(
        &self,
        consumer: &str,
        topic: Option<&str>,
        after: Option<&OutboxEvent>,
        limit: u32,
    ) -> Result<Vec<OutboxEvent>> {
        let seq = i64::try_from(after.map_or(0, |event| event.memory_seq))
            .map_err(|_| StorageError::Rejected("invalid outbox cursor".into()))?;
        let key = after.map_or("", |event| event.event_key.as_str());
        let raw = self.read_view().query(|conn| {
            conn.query_map(
                "SELECT event_key,memory_seq,topic,payload_json FROM sto_outbox o
                 WHERE o.memory_seq >= ?3 AND (o.memory_seq,o.event_key) > (?3,?4)
                   AND (?2 IS NULL OR o.topic=?2)
                   AND NOT EXISTS(SELECT 1 FROM sto_outbox_receipts r WHERE r.consumer=?1 AND r.event_key=o.event_key)
                 ORDER BY memory_seq,event_key LIMIT ?5",
                rusqlite::params![consumer, topic, seq, key, limit.min(1000)],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?)),
            )
        })?;
        raw.into_iter()
            .map(|(event_key, seq, topic, payload)| {
                Ok(OutboxEvent {
                    event_key,
                    memory_seq: seq as u64,
                    topic,
                    payload: serde_json::from_str(&payload)
                        .map_err(|_| StorageError::Rejected("corrupt outbox".into()))?,
                })
            })
            .collect()
    }
    pub fn acknowledge_outbox(&self, consumer: &str, event_key: &str) -> Result<()> {
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        conn.execute(
            "INSERT OR IGNORE INTO sto_outbox_receipts(consumer,event_key) VALUES(?1,?2)",
            rusqlite::params![consumer, event_key],
        )?;
        Ok(())
    }
}
