//! Durable import coordination, owned by ING. Queue rows never grant source access.
use crate::{ImportGapReason, ImportPurpose, IngestionError, import_selection::*};
use memoweave_domain::*;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
#[path = "recovered_import_receipts.rs"]
mod recovered_import_receipts;
use recovered_import_receipts::recovered_receipt_id;

const MAX_BATCH_HISTORY: i64 = 64;

pub fn batch_jobs_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 6,
        tables: &["ing_import_batches", "ing_import_batch_items"],
        sql: "CREATE TABLE ing_import_batches(id TEXT PRIMARY KEY,revision INTEGER NOT NULL,epochs_json TEXT NOT NULL,purpose_json TEXT NOT NULL,expected INTEGER NOT NULL,created_ms INTEGER NOT NULL,cancelled INTEGER NOT NULL DEFAULT 0); CREATE TABLE ing_import_batch_items(batch_id TEXT NOT NULL REFERENCES ing_import_batches(id),item_id TEXT NOT NULL UNIQUE,ordinal INTEGER NOT NULL,source_key TEXT NOT NULL UNIQUE,source_json TEXT NOT NULL,metadata_json TEXT,state TEXT NOT NULL,attempt INTEGER NOT NULL DEFAULT 0,result_json TEXT,PRIMARY KEY(batch_id,ordinal)); CREATE INDEX ing_batch_pending ON ing_import_batch_items(batch_id,state,ordinal);",
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BatchItemState {
    AwaitingBytes,
    Queued,
    Running,
    Parsed,
    Partial,
    Failed,
    Cancelled,
    MissingInput,
    Removed,
}
impl BatchItemState {
    fn key(self) -> &'static str {
        match self {
            Self::AwaitingBytes => "awaiting_bytes",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Parsed => "parsed",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::MissingInput => "missing_input",
            Self::Removed => "removed",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchItemResult {
    pub revision: RevisionRef,
    pub units: u32,
    pub gaps: u32,
    pub processing_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gap_reasons: Vec<ImportGapReason>,
}
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchItem {
    pub id: RunId,
    pub source: SourceRef,
    pub metadata: Option<BatchFileSelection>,
    pub state: BatchItemState,
    pub attempt: u32,
    pub result: Option<BatchItemResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gap_reasons: Vec<ImportGapReason>,
}
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportBatch {
    #[serde(default)]
    pub receipt_recovered: bool,
    pub id: RunId,
    pub revision: u64,
    pub epochs: Epochs,
    pub purpose: ImportPurpose,
    pub expected: u32,
    pub created_ms: i64,
    pub cancelled: bool,
    pub items: Vec<BatchItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchOverview {
    #[serde(default)]
    pub receipt_recovered: bool,
    pub id: RunId,
    pub revision: u64,
    pub purpose: ImportPurpose,
    pub expected: u32,
    pub created_ms: i64,
    pub cancelled: bool,
    pub counts: std::collections::BTreeMap<BatchItemState, u32>,
}
impl From<&ImportBatch> for BatchOverview {
    fn from(b: &ImportBatch) -> Self {
        let mut counts = std::collections::BTreeMap::new();
        for i in &b.items {
            *counts.entry(i.state).or_insert(0) += 1;
        }
        Self {
            receipt_recovered: b.receipt_recovered,
            id: b.id,
            revision: b.revision,
            purpose: b.purpose.clone(),
            expected: b.expected,
            created_ms: b.created_ms,
            cancelled: b.cancelled,
            counts,
        }
    }
}
pub struct BatchJobs {
    writer: ModuleWriter,
    reader: ReadView,
    gate: Arc<dyn Fn(&Epochs) -> bool + Send + Sync>,
}
fn failed(_: impl std::fmt::Display) -> IngestionError {
    IngestionError::Persistence("batch_jobs".into())
}
fn invalid() -> IngestionError {
    IngestionError::Invalid
}
fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, IngestionError> {
    serde_json::from_str(raw).map_err(failed)
}
impl BatchJobs {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        gate: Arc<dyn Fn(&Epochs) -> bool + Send + Sync>,
    ) -> Self {
        Self {
            writer,
            reader,
            gate,
        }
    }
    fn command(
        &self,
        id: RunId,
        revision: u64,
        epochs: &Epochs,
        operation: &str,
        body: &serde_json::Value,
        apply: impl FnOnce(
            &memoweave_storage::TxContext<'_>,
        ) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<(), IngestionError> {
        let hash = format!("{:x}", Sha256::digest(body.to_string()));
        let spec = CommandSpec {
            idempotency_key: format!("ing:batch:{id}:{revision}:{operation}"),
            input_hash: hash,
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if (self.gate)(epochs){Ok(())}else{Err(StorageError::Rejected("batch_revoked".into()))},|tx|{
            let n=tx.execute("UPDATE ing_import_batches SET revision=revision+1 WHERE id=?1 AND revision=?2",rusqlite::params![id.to_string(),revision as i64])?;
            if n!=1{return Err(StorageError::Conflict)}
            apply(tx)
        }).map_err(failed)?;
        Ok(())
    }
    /// Core chooses SourceRefs before saving bytes. A crash cannot invent a Stored receipt.
    pub fn begin(
        &self,
        selection: &BatchSelection,
        sources: &[SourceRef],
        purpose: ImportPurpose,
        epochs: Epochs,
        created_ms: i64,
    ) -> Result<ImportBatch, IngestionError> {
        selection.validate().map_err(|_| invalid())?;
        epochs.validate().map_err(|_| invalid())?;
        if selection.files.is_empty()
            || sources.len() != selection.files.len()
            || !matches!(purpose, ImportPurpose::Background | ImportPurpose::Template)
            || created_ms <= 0
            || sources.iter().any(|s| s.validate().is_err())
            || sources
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != sources.len()
        {
            return Err(invalid());
        }
        let body = serde_json::json!({"selection":selection,"sources":sources,"purpose":purpose,"epochs":epochs,"created_ms":created_ms});
        let spec = CommandSpec {
            idempotency_key: format!("ing:batch:{}:begin", selection.id),
            input_hash: format!("{:x}", Sha256::digest(body.to_string())),
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if (self.gate)(&epochs){Ok(())}else{Err(StorageError::Rejected("batch_revoked".into()))},|tx|{
            let active_count: i64 = tx.query_row(
                "SELECT count(*) FROM ing_import_batches b WHERE b.cancelled=0 AND EXISTS(SELECT 1 FROM ing_import_batch_items i WHERE i.batch_id=b.id AND i.state IN ('awaiting_bytes','queued','running'))",
                [],
                |r| r.get(0),
            )?;
            if active_count >= MAX_BATCH_HISTORY {
                return Err(StorageError::Rejected("batch_history_full".into()));
            }
            let total_count: i64 =
                tx.query_row("SELECT count(*) FROM ing_import_batches", [], |r| r.get(0))?;
            if total_count >= MAX_BATCH_HISTORY {
                let to_prune = (total_count - MAX_BATCH_HISTORY) + 1;
                let prunable = tx.query_map(
                    "SELECT b.id FROM ing_import_batches b WHERE b.cancelled!=0 OR NOT EXISTS(SELECT 1 FROM ing_import_batch_items i WHERE i.batch_id=b.id AND i.state IN ('awaiting_bytes','queued','running')) ORDER BY b.created_ms ASC, b.id ASC LIMIT ?1",
                    [to_prune],
                    |r| r.get::<_, String>(0),
                )?;
                if (prunable.len() as i64) < to_prune {
                    return Err(StorageError::Rejected("batch_history_full".into()));
                }
                for old_id in prunable {
                    tx.execute("DELETE FROM ing_import_batch_items WHERE batch_id=?1", [&old_id])?;
                    tx.execute("DELETE FROM ing_import_batches WHERE id=?1", [&old_id])?;
                }
            }
            tx.execute("INSERT INTO ing_import_batches VALUES(?1,1,?2,?3,?4,?5,0)",rusqlite::params![selection.id.to_string(),serde_json::to_string(&epochs).unwrap(),serde_json::to_string(&purpose).unwrap(),sources.len() as u32,created_ms])?;
            for (ordinal,(file,source)) in selection.files.iter().zip(sources).enumerate(){tx.execute("INSERT INTO ing_import_batch_items(batch_id,item_id,ordinal,source_key,source_json,metadata_json,state) VALUES(?1,?2,?3,?4,?5,?6,'awaiting_bytes')",rusqlite::params![selection.id.to_string(),file.id.to_string(),ordinal as u32,source.idempotency_key(),serde_json::to_string(source).unwrap(),serde_json::to_string(file).unwrap()])?;}
            Ok(serde_json::json!(true))
        }).map_err(failed)?;
        self.get(selection.id)
    }
    pub fn get(&self, id: RunId) -> Result<ImportBatch, IngestionError> {
        let (revision,epochs,purpose,expected,created_ms,cancelled)=self.reader.query(|c|c.query_row("SELECT revision,epochs_json,purpose_json,expected,created_ms,cancelled FROM ing_import_batches WHERE id=?1",[id.to_string()],|r|Ok((r.get::<_,i64>(0)? as u64,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u32>(3)?,r.get::<_,i64>(4)?,r.get::<_,bool>(5)?)))).map_err(failed)?;
        let epochs: Epochs = decode(&epochs)?;
        if !(self.gate)(&epochs) {
            return Err(IngestionError::Unavailable(
                crate::UnavailableReason::PermissionDenied,
            ));
        }
        let rows=self.reader.query(|c|c.query_map("SELECT item_id,source_json,metadata_json,state,attempt,result_json FROM ing_import_batch_items WHERE batch_id=?1 ORDER BY ordinal LIMIT 1001",[id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,String>(3)?,r.get::<_,u32>(4)?,r.get::<_,Option<String>>(5)?)))).map_err(failed)?;
        if rows.len() > 1000 {
            return Err(invalid());
        }
        let mut items = Vec::new();
        for (id, source, metadata, state, attempt, result) in rows {
            let decoded_result: Option<BatchItemResult> =
                result.map(|v| decode(&v)).transpose()?;
            let gap_reasons = decoded_result
                .as_ref()
                .map(|r| r.gap_reasons.clone())
                .unwrap_or_default();
            items.push(BatchItem {
                id: decode(&format!("\"{id}\""))?,
                source: decode(&source)?,
                metadata: metadata.map(|v| decode(&v)).transpose()?,
                state: decode(&format!("\"{state}\""))?,
                attempt,
                result: decoded_result,
                gap_reasons,
            })
        }
        if !(self.gate)(&epochs) {
            return Err(IngestionError::Unavailable(
                crate::UnavailableReason::PermissionDenied,
            ));
        }
        Ok(ImportBatch {
            receipt_recovered: items.len() == 1 && id == recovered_receipt_id(&items[0].source),
            id,
            revision,
            epochs,
            purpose: decode(&purpose)?,
            expected,
            created_ms,
            cancelled,
            items,
        })
    }
    /// IDs only; retrieving a batch rechecks its original authorization epoch.
    pub fn ids(&self) -> Result<Vec<RunId>, IngestionError> {
        self.reader
            .query(|c| {
                c.query_map(
                    "SELECT id FROM ing_import_batches ORDER BY created_ms DESC,id DESC LIMIT 64",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?
            .into_iter()
            .map(|id| decode(&format!("\"{id}\"")))
            .collect()
    }
    pub fn contains(&self, id: RunId) -> Result<bool, IngestionError> {
        self.reader
            .query(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ing_import_batches WHERE id=?1)",
                    [id.to_string()],
                    |r| r.get(0),
                )
            })
            .map_err(failed)
    }

    /// Durable native adoption actions in a time range. The timestamp describes
    /// the import action, never the occurrence time of the imported material.
    /// Unlike the recent-batches panel this must not silently keep only 64 rows.
    pub fn activity_ids(
        &self,
        start_ms: i64,
        end_ms: i64,
        known_ms: i64,
    ) -> Result<Vec<RunId>, IngestionError> {
        if start_ms >= end_ms {
            return Err(invalid());
        }
        let rows = self.reader.query(|c| c.query_map(
            "SELECT id FROM ing_import_batches WHERE created_ms>=?1 AND created_ms<?2 AND created_ms<=?3 ORDER BY created_ms DESC,id LIMIT 10001",
            rusqlite::params![start_ms,end_ms,known_ms], |r| r.get::<_,String>(0),
        )).map_err(failed)?;
        if rows.len() > 10000 {
            return Err(IngestionError::Invalid);
        }
        rows.iter()
            .map(|id| serde_json::from_value(serde_json::json!(id)).map_err(failed))
            .collect()
    }
    pub fn overview(&self, id: RunId) -> Result<BatchOverview, IngestionError> {
        let (revision,epochs,purpose,expected,created_ms,cancelled)=self.reader.query(|c|c.query_row("SELECT revision,epochs_json,purpose_json,expected,created_ms,cancelled FROM ing_import_batches WHERE id=?1",[id.to_string()],|r|Ok((r.get::<_,i64>(0)? as u64,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u32>(3)?,r.get::<_,i64>(4)?,r.get::<_,bool>(5)?)))).map_err(failed)?;
        let epochs: Epochs = decode(&epochs)?;
        if !(self.gate)(&epochs) {
            return Err(invalid());
        }
        let rows=self.reader.query(|c|c.query_map("SELECT state,count(*) FROM ing_import_batch_items WHERE batch_id=?1 GROUP BY state",[id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?)))).map_err(failed)?;
        let mut counts = std::collections::BTreeMap::new();
        for (state, count) in rows {
            counts.insert(decode(&format!("\"{state}\""))?, count);
        }
        if !(self.gate)(&epochs) {
            return Err(invalid());
        }
        Ok(BatchOverview {
            receipt_recovered: expected == 1 && id.as_uuid().get_version_num() == 8 && self.get(id)?.receipt_recovered,
            id,
            revision,
            purpose: decode(&purpose)?,
            expected,
            created_ms,
            cancelled,
            counts,
        })
    }
    /// A restrictive liveness check; this never authorizes reading the source.
    pub fn permits_item(&self, batch: RunId, item: RunId, running: bool) -> bool {
        self.reader.query(|c|c.query_row("SELECT count(*) FROM ing_import_batch_items i JOIN ing_import_batches b ON b.id=i.batch_id WHERE b.id=?1 AND i.item_id=?2 AND b.cancelled=0 AND i.metadata_json IS NOT NULL AND ((?3=1 AND i.state='running') OR (?3=0 AND i.state='awaiting_bytes'))",rusqlite::params![batch.to_string(),item.to_string(),running],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1)
    }
    pub fn transition(
        &self,
        batch: &ImportBatch,
        item: RunId,
        from: BatchItemState,
        to: BatchItemState,
        result: Option<BatchItemResult>,
    ) -> Result<(), IngestionError> {
        use BatchItemState::*;
        let legal = matches!(
            (from, to),
            (AwaitingBytes, Queued | MissingInput | Failed)
                | (Queued, Running)
                | (Running, Parsed | Partial | Failed | Queued)
                | (Failed | Partial, Queued)
        );
        if !legal
            || (batch.cancelled && to != Cancelled)
            || matches!(to, Parsed | Partial) != result.is_some()
        {
            return Err(invalid());
        }
        let body = serde_json::json!({"item":item,"from":from,"to":to,"result":result});
        self.command(batch.id,batch.revision,&batch.epochs,"transition",&body,|tx|{
            let n=tx.execute("UPDATE ing_import_batch_items SET state=?1,attempt=attempt+?2,result_json=?3 WHERE batch_id=?4 AND item_id=?5 AND state=?6",rusqlite::params![to.key(),u32::from(to==Running),result.as_ref().map(|r|serde_json::to_string(r).unwrap()),batch.id.to_string(),item.to_string(),from.key()])?;
            if n!=1{return Err(StorageError::Conflict)} Ok(serde_json::json!(true))
        })
    }
    pub fn cancel(&self, batch: &ImportBatch) -> Result<(), IngestionError> {
        // Restrictive control must still win when a parser advances the revision.
        let spec = CommandSpec {
            idempotency_key: format!("ing:batch:{}:cancel", batch.id),
            input_hash: format!("{:x}", Sha256::digest(batch.id.to_string())),
            epochs: batch.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if (self.gate)(&batch.epochs){Ok(())}else{Err(StorageError::Rejected("batch_revoked".into()))},|tx|{
            tx.execute("UPDATE ing_import_batches SET revision=revision+1,cancelled=1 WHERE id=?1",[batch.id.to_string()])?;
            tx.execute("UPDATE ing_import_batch_items SET state='cancelled' WHERE batch_id=?1 AND state IN ('awaiting_bytes','queued','running')",[batch.id.to_string()])?;
            Ok(serde_json::json!(true))
        }).map_err(failed)?;
        Ok(())
    }
}
