//! Local work-text provider acknowledgements for an exact retention deadline.
use super::*;

const KEY_PREFIX: &str = "ING.text:";

pub fn source_text_key(source: &SourceRef) -> String {
    format!("{KEY_PREFIX}{}", source.idempotency_key())
}

pub fn text_cleanup_receipts_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 5,
        tables: &["lif_text_cleanup_receipts"],
        sql: "CREATE TABLE lif_text_cleanup_receipts(
                 entry_key TEXT NOT NULL, deadline_ms INTEGER NOT NULL,
                 owners INTEGER NOT NULL CHECK(owners>0),
                 PRIMARY KEY(entry_key,deadline_ms)
              );",
    }
}

pub fn text_cleanup_schedule_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 7,
        tables: &["lif_retention_entries"],
        sql: "CREATE INDEX lif_due_source_text ON lif_retention_entries(deadline_ms,entry_key)
              WHERE cleaned=0 AND entry_key GLOB 'ING.text:*';",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TextCleanupOwner {
    Ingestion,
    IngestionDependencies,
    Retrieval,
    RetrievalDependencies,
    Memory,
    MemoryDependencies,
    Understanding,
    UnderstandingDependencies,
    Tasks,
    Reports,
    Procedures,
    Identity,
    Execution,
}

impl TextCleanupOwner {
    pub const OWNERS: [Self; 9] = [
        Self::Ingestion,
        Self::Retrieval,
        Self::Memory,
        Self::Understanding,
        Self::Tasks,
        Self::Reports,
        Self::Procedures,
        Self::Identity,
        Self::Execution,
    ];

    pub const STEPS: [Self; 13] = [
        Self::Ingestion,
        Self::IngestionDependencies,
        Self::Retrieval,
        Self::RetrievalDependencies,
        Self::Memory,
        Self::MemoryDependencies,
        Self::Understanding,
        Self::UnderstandingDependencies,
        Self::Tasks,
        Self::Reports,
        Self::Procedures,
        Self::Identity,
        Self::Execution,
    ];

    pub(super) fn bit(self) -> i64 {
        match self {
            Self::Ingestion => 1,
            Self::IngestionDependencies => 16,
            Self::Retrieval => 2,
            Self::RetrievalDependencies => 32,
            Self::Memory => 4,
            Self::MemoryDependencies => 64,
            Self::Understanding => 8,
            Self::UnderstandingDependencies => 128,
            Self::Tasks => 256,
            Self::Reports => 512,
            Self::Procedures => 1024,
            Self::Identity => 2048,
            Self::Execution => 4096,
        }
    }

    pub fn module_id(self) -> &'static str {
        match self {
            Self::Ingestion | Self::IngestionDependencies => "ING",
            Self::Retrieval | Self::RetrievalDependencies => "RET",
            Self::Memory | Self::MemoryDependencies => "MEM",
            Self::Understanding | Self::UnderstandingDependencies => "UND",
            Self::Tasks => "TSK",
            Self::Reports => "RPT",
            Self::Procedures => "PRC",
            Self::Identity => "IDN",
            Self::Execution => "EXE",
        }
    }

    pub(super) fn confirmed_by(self, mask: i64) -> bool {
        let dependency = match self {
            Self::Ingestion => Some(Self::IngestionDependencies),
            Self::Retrieval => Some(Self::RetrievalDependencies),
            Self::Memory => Some(Self::MemoryDependencies),
            Self::Understanding => Some(Self::UnderstandingDependencies),
            _ => None,
        };
        mask & self.bit() != 0 && dependency.is_none_or(|step| mask & step.bit() != 0)
    }

    fn step_id(self) -> &'static str {
        match self {
            Self::IngestionDependencies => "ING.dependencies",
            Self::RetrievalDependencies => "RET.dependencies",
            Self::MemoryDependencies => "MEM.dependencies",
            Self::UnderstandingDependencies => "UND.dependencies",
            _ => self.module_id(),
        }
    }

    pub fn prerequisites(self) -> &'static [Self] {
        match self {
            Self::Ingestion => &[],
            Self::RetrievalDependencies => &[
                Self::Ingestion,
                Self::IngestionDependencies,
                Self::Retrieval,
            ],
            Self::MemoryDependencies => {
                &[Self::Ingestion, Self::IngestionDependencies, Self::Memory]
            }
            Self::UnderstandingDependencies => &[
                Self::Ingestion,
                Self::IngestionDependencies,
                Self::Understanding,
            ],
            Self::Tasks | Self::Reports => &[
                Self::Ingestion,
                Self::IngestionDependencies,
                Self::Understanding,
                Self::UnderstandingDependencies,
            ],
            Self::Procedures | Self::Identity | Self::Execution => {
                &[Self::Ingestion, Self::IngestionDependencies]
            }
            _ => &[Self::Ingestion],
        }
    }
}

impl RetentionStore {
    /// Page only the outstanding work for the registered local text providers.
    pub fn pending_text_cleanup_page(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        self.pending_text_cleanup_page_for(after, limit, &TextCleanupOwner::STEPS)
    }

    /// Select a subset of work while the remaining providers cannot process it.
    pub fn pending_text_cleanup_page_for(
        &self,
        after: Option<&str>,
        limit: usize,
        owners: &[TextCleanupOwner],
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        if !(1..=256).contains(&limit)
            || after.is_some_and(|key| !safe_key(key))
            || owners.is_empty()
        {
            return Err(LifecycleError::Invalid);
        }
        let required = owners.iter().fold(0, |mask, owner| mask | owner.bit());
        let catalog = self.state.read().map_err(fail)?;
        if catalog.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        let rows = self.reader.query(|db| db.query_map(
            "SELECT e.entry_key,e.deadline_ms FROM lif_retention_entries e INDEXED BY lif_due_source_text
             LEFT JOIN lif_text_cleanup_receipts r ON r.entry_key=e.entry_key AND r.deadline_ms=e.deadline_ms
             WHERE e.entry_key>?1 AND e.cleaned=0 AND e.entry_key GLOB 'ING.text:*' AND e.deadline_ms<=?2
               AND (COALESCE(r.owners,0) & ?3)<>?3
               AND json_extract(e.body_json,'$.owner')='ING' AND json_extract(e.body_json,'$.class')='work_text'
               AND json_array_length(e.body_json,'$.sources')=1
               AND e.entry_key=?5||json_extract(e.body_json,'$.sources[0].device_id')||':'||
                   json_extract(e.body_json,'$.sources[0].stream_id')||':'||json_extract(e.body_json,'$.sources[0].sequence')
             ORDER BY e.entry_key LIMIT ?4",
            rusqlite::params![after.unwrap_or_default(), self.now(), required, limit as u32, KEY_PREFIX],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )).map_err(fail)?;
        rows.into_iter()
            .map(|(key, deadline)| {
                catalog
                    .entries
                    .get(&key)
                    .filter(|e| e.deadline_ms == deadline && !e.cleaned && source_text(e))
                    .cloned()
                    .ok_or(LifecycleError::Stale)
            })
            .collect()
    }

    /// Each entry's confirmations apply only to the supplied exact registration
    /// deadline. Other lifecycle records and remote copies have their own receipts.
    pub fn text_cleanup_receipts(
        &self,
        entries: &[RetentionEntry],
    ) -> Result<BTreeMap<String, BTreeSet<TextCleanupOwner>>, LifecycleError> {
        if entries.len() > 10_000 {
            return Err(LifecycleError::Invalid);
        }
        let keys = entries
            .iter()
            .filter(|e| source_text(e))
            .map(|e| (&e.registration.key, e.deadline_ms))
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let keys = serde_json::to_string(&keys).map_err(fail)?;
        let rows = self.reader.query(|db| db.query_map(
            "SELECT r.entry_key,r.owners FROM json_each(?1) e
             JOIN lif_text_cleanup_receipts r ON r.entry_key=json_extract(e.value,'$[0]')
             AND r.deadline_ms=json_extract(e.value,'$[1]')
             JOIN lif_retention_entries current ON current.entry_key=r.entry_key AND current.deadline_ms=r.deadline_ms",
            [&keys], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )).map_err(fail)?;
        Ok(rows
            .into_iter()
            .map(|(key, mask)| {
                (
                    key,
                    TextCleanupOwner::STEPS
                        .into_iter()
                        .filter(|owner| mask & owner.bit() != 0)
                        .collect(),
                )
            })
            .collect())
    }

    /// Call after the local owner has actually completed the cleanup for every
    /// entry in the batch. Marking a provider leaves the overall entry pending.
    pub fn record_text_cleanup(
        &self,
        owner: TextCleanupOwner,
        entries: &[RetentionEntry],
        epochs: Epochs,
        authority: &dyn Fn() -> bool,
    ) -> Result<(), LifecycleError> {
        if entries.is_empty()
            || entries.len() > 256
            || entries.iter().any(|e| !source_text(e))
            || epochs.validate().is_err()
        {
            return Err(LifecycleError::Invalid);
        }
        let mut entries = entries.iter().collect::<Vec<_>>();
        entries.sort_unstable_by_key(|e| e.registration.key.as_str());
        if entries
            .windows(2)
            .any(|pair| pair[0].registration.key == pair[1].registration.key)
        {
            return Err(LifecycleError::Invalid);
        }
        let _serial = self.serial.lock().map_err(fail)?;
        let live = || authority() && entries.iter().all(|entry| self.is_due(entry));
        if !live() {
            return Err(LifecycleError::Stale);
        }
        let hash = digest(&entries)?;
        let spec = CommandSpec {
            idempotency_key: format!("lif:text-cleanup:{}:{hash}", owner.step_id()),
            input_hash: hash,
            epochs,
            compare_and_swap: vec![],
        };
        self.writer.command(&spec, || {
            if live() { Ok(()) } else { Err(StorageError::Rejected("work-text-cleanup-revoked".into())) }
        }, |tx| {
            for expected in &entries {
                let key = &expected.registration.key;
                let (raw, deadline, cleaned) = tx.query_row(
                    "SELECT body_json,deadline_ms,cleaned FROM lif_retention_entries WHERE entry_key=?1", [key],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?)),
                )?;
                let registration: RetentionRegistration = serde_json::from_str(&raw).map_err(|_| StorageError::Conflict)?;
                if registration != expected.registration || deadline != expected.deadline_ms || cleaned {
                    return Err(StorageError::Conflict);
                }
                let prior: i64 = tx.query_row(
                    "SELECT COALESCE((SELECT owners FROM lif_text_cleanup_receipts WHERE entry_key=?1 AND deadline_ms=?2),0)",
                    rusqlite::params![key, deadline], |r| r.get(0),
                )?;
                if owner.prerequisites().iter().any(|step| prior & step.bit() == 0) {
                    return Err(StorageError::Rejected("source-text-cleanup-prerequisite-pending".into()));
                }
                tx.execute(
                    "INSERT INTO lif_text_cleanup_receipts VALUES(?1,?2,?3)
                     ON CONFLICT(entry_key,deadline_ms) DO UPDATE SET owners=owners|excluded.owners",
                    rusqlite::params![key, deadline, owner.bit()],
                )?;
            }
            Ok(json!(true))
        }).map_err(fail)?;
        Ok(())
    }
}

pub(super) fn source_text(entry: &RetentionEntry) -> bool {
    let [source] = entry.registration.sources.as_slice() else {
        return false;
    };
    entry.registration.owner == "ING"
        && entry.registration.class == RetentionClass::WorkText
        && entry.registration.key == source_text_key(source)
}
