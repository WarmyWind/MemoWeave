//! Durable, content-free handoff from parsed imports to assignment analysis.
//! This ledger does not claim that general facts or entities have been organized.
use crate::UnderstandingError;
use memoweave_domain::*;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

pub fn migration() -> Migration {
    Migration {
        owner: "UND",
        version: 5,
        tables: &["und_import_analysis"],
        sql: "CREATE TABLE und_import_analysis(item_id TEXT PRIMARY KEY,batch_id TEXT NOT NULL,source_key TEXT NOT NULL,revision INTEGER NOT NULL,body_json TEXT NOT NULL); CREATE INDEX und_import_analysis_batch ON und_import_analysis(batch_id,item_id);",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisState {
    Queued,
    WaitingModel,
    WaitingOwner,
    Running,
    Completed,
    Partial,
    Failed,
    Cancelled,
}
impl AnalysisState {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Partial | Self::Failed | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalysisResult {
    pub job: JobId,
    pub processed_units: u32,
    pub skipped_units: u32,
    pub candidates: u32,
    #[serde(default)]
    pub processing_warnings: Vec<String>,
    pub complete: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportAnalysis {
    pub batch: RunId,
    pub item: RunId,
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub revision: u64,
    pub attempt: u32,
    /// Reused while waiting; replaced only by explicit retry/cold interruption.
    pub operation: RunId,
    pub state: AnalysisState,
    pub result: Option<AnalysisResult>,
}
pub type AnalysisGate = Arc<dyn Fn(&SourceRef, &RevisionRef) -> bool + Send + Sync>;

pub struct ImportAnalysisQueue {
    writer: ModuleWriter,
    reader: ReadView,
    gate: AnalysisGate,
    edits: Mutex<()>,
}
fn failed(_: impl std::fmt::Display) -> UnderstandingError {
    UnderstandingError::Persistence
}
impl ImportAnalysisQueue {
    pub fn new(writer: ModuleWriter, reader: ReadView, gate: AnalysisGate) -> Self {
        Self {
            writer,
            reader,
            gate,
            edits: Mutex::new(()),
        }
    }
    fn read(&self, item: RunId) -> Result<Option<ImportAnalysis>, UnderstandingError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json FROM und_import_analysis WHERE item_id=?1",
                    [item.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        rows.first()
            .map(|raw| serde_json::from_str(raw).map_err(failed))
            .transpose()
    }
    fn save(
        &self,
        next: &ImportAnalysis,
        expected: u64,
        epochs: &Epochs,
    ) -> Result<(), UnderstandingError> {
        if next.revision > 9_007_199_254_740_991 || next.attempt > 1_000_000 {
            return Err(UnderstandingError::Invalid);
        }
        let body = serde_json::to_string(next).map_err(failed)?;
        let command = CommandSpec {
            idempotency_key: format!("und:import-analysis:{}:{}", next.item, next.revision),
            input_hash: format!("{:x}", Sha256::digest(&body)),
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&command, || {
            // Restrictive bookkeeping may finish after permission withdrawal;
            // it contains no source text, names, paths or extracted candidates.
            if next.state == AnalysisState::Cancelled || (self.gate)(&next.source, &next.source_revision) {
                Ok(())
            } else { Err(StorageError::Rejected("analysis_revoked".into())) }
        }, |tx| {
            if expected == 0 {
                let count = tx.query_row("SELECT count(*) FROM und_import_analysis", [], |r| r.get::<_, u32>(0))?;
                if count >= 64000 { return Err(StorageError::Rejected("analysis_history_full".into())); }
                tx.execute("INSERT INTO und_import_analysis VALUES(?1,?2,?3,?4,?5)", rusqlite::params![next.item.to_string(),next.batch.to_string(),next.source.idempotency_key(),next.revision as i64,body])?;
            } else {
                let n = tx.execute("UPDATE und_import_analysis SET revision=?1,body_json=?2 WHERE item_id=?3 AND revision=?4", rusqlite::params![next.revision as i64,body,next.item.to_string(),expected as i64])?;
                if n != 1 { return Err(StorageError::Conflict); }
            }
            Ok(serde_json::json!(true))
        }).map_err(failed)?;
        Ok(())
    }
    pub fn enqueue(
        &self,
        batch: RunId,
        item: RunId,
        source: SourceRef,
        revision: RevisionRef,
        epochs: &Epochs,
    ) -> Result<ImportAnalysis, UnderstandingError> {
        let _edit = self.edits.lock().map_err(failed)?;
        source.validate().map_err(|_| UnderstandingError::Invalid)?;
        if revision.number == 0 {
            return Err(UnderstandingError::Invalid);
        }
        epochs.validate().map_err(|_| UnderstandingError::Invalid)?;
        if let Some(old) = self.read(item)? {
            if old.batch != batch || old.source != source {
                return Err(UnderstandingError::Invalid);
            }
            if old.source_revision == revision {
                return if (self.gate)(&source, &revision) {
                    Ok(old)
                } else {
                    Err(UnderstandingError::Unavailable)
                };
            }
            // A genuine new parsed revision must not inherit an old success.
            let next = ImportAnalysis {
                source_revision: revision,
                revision: old.revision + 1,
                operation: RunId::new(),
                attempt: 1,
                state: AnalysisState::Queued,
                result: None,
                ..old
            };
            self.save(&next, next.revision - 1, epochs)?;
            return Ok(next);
        }
        let next = ImportAnalysis {
            batch,
            item,
            source,
            source_revision: revision,
            revision: 1,
            attempt: 1,
            operation: RunId::new(),
            state: AnalysisState::Queued,
            result: None,
        };
        self.save(&next, 0, epochs)?;
        Ok(next)
    }
    pub fn transition(
        &self,
        old: &ImportAnalysis,
        state: AnalysisState,
        result: Option<AnalysisResult>,
        epochs: &Epochs,
    ) -> Result<ImportAnalysis, UnderstandingError> {
        use AnalysisState::*;
        let _edit = self.edits.lock().map_err(failed)?;
        if self.read(old.item)?.as_ref() != Some(old) {
            return Err(UnderstandingError::Unavailable);
        }
        if state == old.state && result == old.result {
            return Ok(old.clone());
        }
        let legal = (!old.state.terminal() && state == Cancelled)
            || matches!(
                (old.state, state),
                (
                    Queued | WaitingModel | WaitingOwner,
                    Queued | WaitingModel | WaitingOwner | Running
                ) | (Running, Completed | Partial | Failed | Queued)
                    | (Failed | Partial, Queued)
            );
        if !legal
            || matches!(state, Completed | Partial) != result.is_some()
            || result.as_ref().is_some_and(|r| {
                (state == Completed) != r.complete
                    || (r.complete && (r.skipped_units != 0 || r.processed_units == 0))
            })
        {
            return Err(UnderstandingError::Invalid);
        }
        let retry = state == Queued && matches!(old.state, Running | Failed | Partial);
        let next = ImportAnalysis {
            revision: old.revision + 1,
            state,
            result,
            attempt: old.attempt + u32::from(retry),
            operation: if retry { RunId::new() } else { old.operation },
            ..old.clone()
        };
        self.save(&next, old.revision, epochs)?;
        Ok(next)
    }
    /// Authorized rows only. Consumers still check a current source before display.
    pub fn batch(&self, batch: RunId) -> Result<Vec<ImportAnalysis>, UnderstandingError> {
        let rows = self.reader.query(|c| c.query_map(
            "SELECT body_json FROM und_import_analysis WHERE batch_id=?1 ORDER BY item_id LIMIT 1001",
            [batch.to_string()], |r| r.get::<_, String>(0),
        )).map_err(failed)?;
        if rows.len() > 1000 {
            return Err(UnderstandingError::Invalid);
        }
        let mut result = vec![];
        for raw in rows {
            let row: ImportAnalysis = serde_json::from_str(&raw).map_err(failed)?;
            if (self.gate)(&row.source, &row.source_revision) {
                result.push(row);
            }
        }
        Ok(result)
    }
}
