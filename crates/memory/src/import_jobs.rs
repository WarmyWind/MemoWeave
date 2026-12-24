//! Durable imported-memory work, with content-free progress and encrypted,
//! evidence-checked proposals for resuming after an interrupted model run.
use crate::{MemoryError, MemoryRepository, imported::*};
use memoweave_domain::ports::LifecycleCommand;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

pub fn migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 6,
        tables: &["mem_import_jobs", "mem_import_chunks"],
        sql: "CREATE TABLE mem_import_jobs(item_id TEXT PRIMARY KEY,batch_id TEXT NOT NULL,source_key TEXT NOT NULL,source_revision TEXT NOT NULL,revision INTEGER NOT NULL,body_json TEXT NOT NULL); CREATE INDEX mem_import_jobs_batch ON mem_import_jobs(batch_id,item_id); CREATE TABLE mem_import_chunks(chunk_key TEXT PRIMARY KEY,item_id TEXT NOT NULL,source_key TEXT NOT NULL,source_revision TEXT NOT NULL,proposal_json TEXT NOT NULL); CREATE INDEX mem_import_chunks_source ON mem_import_chunks(source_key);",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryJobState {
    Queued,
    WaitingModel,
    WaitingPermission,
    Running,
    Completed,
    Partial,
    Failed,
    Cancelled,
}
impl MemoryJobState {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Partial | Self::Failed | Self::Cancelled
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportModelBinding {
    pub configuration_revision: u64,
    pub identity: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryJobResult {
    pub model: String,
    pub provider: String,
    pub configuration_revision: u64,
    pub input_chunks: u32,
    pub processed_chunks: u32,
    pub reused_chunks: u32,
    pub facts: u32,
    pub entity_mentions: u32,
    pub conflicts: u32,
    pub already_present: u32,
    pub model_admissions: u32,
    pub complete: bool,
    pub elapsed_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryJobFailure {
    ModelUnavailable,
    ModelOutputRejected,
    SourceChanged,
    Interrupted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportMemoryJob {
    pub batch: RunId,
    pub item: RunId,
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub revision: u64,
    pub attempt: u32,
    pub state: MemoryJobState,
    pub binding: Option<ImportModelBinding>,
    pub result: Option<MemoryJobResult>,
    pub failure: Option<MemoryJobFailure>,
}
pub struct MemoryJobUpdate {
    pub state: MemoryJobState,
    pub binding: Option<ImportModelBinding>,
    pub result: Option<MemoryJobResult>,
    pub failure: Option<MemoryJobFailure>,
}
impl MemoryJobUpdate {
    pub fn state(state: MemoryJobState) -> Self {
        Self {
            state,
            binding: None,
            result: None,
            failure: None,
        }
    }
}
pub type ImportJobGate = Arc<dyn Fn(&SourceRef, &RevisionRef) -> bool + Send + Sync>;
pub struct ImportMemoryQueue {
    writer: ModuleWriter,
    reader: ReadView,
    gate: ImportJobGate,
    edits: Mutex<()>,
}
fn persistence(_: impl std::fmt::Display) -> MemoryError {
    MemoryError::Persistence("import_memory_queue".into())
}
fn spec(key: String, body: &str, epochs: &Epochs) -> CommandSpec {
    CommandSpec {
        idempotency_key: key,
        input_hash: format!("{:x}", Sha256::digest(body)),
        epochs: epochs.clone(),
        compare_and_swap: vec![],
    }
}
impl ImportMemoryQueue {
    pub fn new(writer: ModuleWriter, reader: ReadView, gate: ImportJobGate) -> Self {
        Self {
            writer,
            reader,
            gate,
            edits: Mutex::new(()),
        }
    }
    fn read(&self, item: RunId) -> Result<Option<ImportMemoryJob>, MemoryError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json FROM mem_import_jobs WHERE item_id=?1",
                    [item.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        rows.first()
            .map(|s| serde_json::from_str(s).map_err(persistence))
            .transpose()
    }
    fn save(
        &self,
        next: &ImportMemoryJob,
        expected: u64,
        epochs: &Epochs,
    ) -> Result<(), MemoryError> {
        if next.revision > MAX_WIRE_INTEGER || next.attempt > 1_000_000 {
            return Err(MemoryError::Invalid);
        }
        epochs.validate().map_err(|_| MemoryError::Invalid)?;
        let body = serde_json::to_string(next).map_err(persistence)?;
        self.writer.command(&spec(format!("mem:import-job:{}:{}",next.item,next.revision),&body,epochs),||{
            if next.state==MemoryJobState::Cancelled||(self.gate)(&next.source,&next.source_revision){Ok(())}else{Err(StorageError::Rejected("memory-import-revoked".into()))}
        },|tx|{
            if expected==0 {
                let count=tx.query_row("SELECT count(*) FROM mem_import_jobs",[],|r|r.get::<_,u32>(0))?;
                if count>=64000{return Err(StorageError::Rejected("memory-import-history-full".into()));}
                tx.execute("INSERT INTO mem_import_jobs VALUES(?1,?2,?3,?4,?5,?6)",rusqlite::params![next.item.to_string(),next.batch.to_string(),next.source.idempotency_key(),next.source_revision.revision_id.to_string(),next.revision as i64,body])?;
            }else{
                let count=tx.execute("UPDATE mem_import_jobs SET source_revision=?1,revision=?2,body_json=?3 WHERE item_id=?4 AND revision=?5",rusqlite::params![next.source_revision.revision_id.to_string(),next.revision as i64,body,next.item.to_string(),expected as i64])?;
                if count!=1{return Err(StorageError::Conflict);}
                tx.execute("DELETE FROM mem_import_chunks WHERE item_id=?1 AND source_revision<>?2",[next.item.to_string(),next.source_revision.revision_id.to_string()])?;
            }
            if matches!(next.state,MemoryJobState::Completed|MemoryJobState::Cancelled){tx.execute("DELETE FROM mem_import_chunks WHERE item_id=?1",[next.item.to_string()])?;}
            Ok(serde_json::json!(true))
        }).map_err(persistence)?;
        Ok(())
    }
    pub fn enqueue(
        &self,
        batch: RunId,
        item: RunId,
        source: SourceRef,
        revision: RevisionRef,
        epochs: &Epochs,
    ) -> Result<ImportMemoryJob, MemoryError> {
        let _lock = self.edits.lock().map_err(persistence)?;
        source.validate().map_err(|_| MemoryError::Invalid)?;
        if revision.number == 0 || revision.number > MAX_WIRE_INTEGER {
            return Err(MemoryError::Invalid);
        }
        let old = self.read(item)?;
        if let Some(old) = &old {
            if old.batch != batch || old.source != source {
                return Err(MemoryError::Invalid);
            }
            if old.source_revision == revision {
                return if (self.gate)(&source, &revision) {
                    Ok(old.clone())
                } else {
                    Err(MemoryError::Unavailable)
                };
            }
            if old.source_revision.entity_id != revision.entity_id
                || old.source_revision.number >= revision.number
            {
                return Err(MemoryError::Conflict);
            }
        }
        let expected = old.as_ref().map_or(0, |j| j.revision);
        let next = ImportMemoryJob {
            batch,
            item,
            source,
            source_revision: revision,
            revision: expected + 1,
            attempt: 1,
            state: MemoryJobState::Queued,
            binding: None,
            result: None,
            failure: None,
        };
        self.save(&next, expected, epochs)?;
        Ok(next)
    }
    pub fn transition(
        &self,
        old: &ImportMemoryJob,
        update: MemoryJobUpdate,
        epochs: &Epochs,
    ) -> Result<ImportMemoryJob, MemoryError> {
        use MemoryJobState::*;
        let _lock = self.edits.lock().map_err(persistence)?;
        if self.read(old.item)?.as_ref() != Some(old) {
            return Err(MemoryError::Conflict);
        }
        let MemoryJobUpdate {
            state,
            binding,
            result,
            failure,
        } = update;
        let binding = if state == Running {
            binding
        } else {
            old.binding.clone()
        };
        if old.state == state
            && old.binding == binding
            && old.result == result
            && old.failure == failure
        {
            return Ok(old.clone());
        }
        let legal = (!matches!(old.state,Completed|Cancelled) && state == Cancelled)
            || matches!(
                (old.state, state),
                (
                    Queued | WaitingModel | WaitingPermission,
                    Queued | WaitingModel | WaitingPermission | Running
                ) | (
                    Running,
                    Completed | Partial | Failed | Queued | WaitingModel | WaitingPermission
                ) | (Partial | Failed, Queued)
            );
        if !legal
            || matches!(state, Completed | Partial) != result.is_some()
            || matches!(state, Failed) != failure.is_some()
            || state == Running
                && binding.as_ref().is_none_or(|b| {
                    b.configuration_revision == 0 || b.identity.is_empty() || b.identity.len() > 256
                })
            || result.as_ref().is_some_and(|r| {
                r.model.is_empty()
                    || r.model.len() > 256
                    || r.provider.is_empty()
                    || r.provider.len() > 128
                    || r.processed_chunks == 0
                    || r.processed_chunks > r.input_chunks
                    || r.reused_chunks > r.processed_chunks
                    || (state == Completed) != r.complete
                    || r.complete && r.input_chunks != r.processed_chunks
                    || binding
                        .as_ref()
                        .is_none_or(|b| b.configuration_revision != r.configuration_revision)
            })
        {
            return Err(MemoryError::Invalid);
        }
        let retry = matches!(old.state, Running | Partial | Failed)
            && matches!(state, Queued | WaitingModel | WaitingPermission);
        let next = ImportMemoryJob {
            revision: old.revision + 1,
            attempt: old.attempt + u32::from(retry),
            state,
            binding,
            result,
            failure,
            ..old.clone()
        };
        self.save(&next, old.revision, epochs)?;
        Ok(next)
    }
    pub fn batch(&self, batch: RunId) -> Result<Vec<ImportMemoryJob>, MemoryError> {
        let rows=self.reader.query(|c|c.query_map("SELECT body_json FROM mem_import_jobs WHERE batch_id=?1 ORDER BY item_id LIMIT 1001",[batch.to_string()],|r|r.get::<_,String>(0))).map_err(persistence)?;
        if rows.len() > 1000 {
            return Err(MemoryError::Invalid);
        }
        let mut output = vec![];
        for raw in rows {
            let row: ImportMemoryJob = serde_json::from_str(&raw).map_err(persistence)?;
            if (self.gate)(&row.source, &row.source_revision) {
                output.push(row);
            }
        }
        Ok(output)
    }
    fn chunk_key(job: &ImportMemoryJob, input: &ImportedInput) -> Result<String, MemoryError> {
        if input.use_scope != UseScope::LongTerm
            || job.state != MemoryJobState::Running
            || input.reference.source != job.source
            || input.reference.source_revision != job.source_revision
            || job.binding.is_none()
        {
            return Err(MemoryError::Invalid);
        }
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    job.item,
                    &job.binding,
                    &input.reference,
                    format!("{:x}", Sha256::digest(input.text.as_bytes()))
                ))
                .map_err(persistence)?
            )
        ))
    }
    pub fn cached_proposal(
        &self,
        job: &ImportMemoryJob,
        input: &ImportedInput,
        live: &dyn Fn() -> bool,
    ) -> Result<Option<ImportedExtraction>, MemoryError> {
        if !live()
            || !(self.gate)(&job.source, &job.source_revision)
            || self.read(job.item)?.as_ref() != Some(job)
        {
            return Err(MemoryError::Unavailable);
        }
        let key = Self::chunk_key(job, input)?;
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT proposal_json FROM mem_import_chunks WHERE chunk_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        if !live()
            || !(self.gate)(&job.source, &job.source_revision)
            || self.read(job.item)?.as_ref() != Some(job)
        {
            return Err(MemoryError::Unavailable);
        }
        rows.first()
            .map(|s| serde_json::from_str(s).map_err(persistence))
            .transpose()
    }
    /// The caller first uses MEM's read-only exact-evidence validation. This is
    /// encrypted model recovery state, not an adopted fact or confirmation.
    pub fn cache_proposal(
        &self,
        job: &ImportMemoryJob,
        input: &ImportedInput,
        proposal: &ImportedExtraction,
        live: &dyn Fn() -> bool,
    ) -> Result<(), MemoryError> {
        if !live() || self.read(job.item)?.as_ref() != Some(job) {
            return Err(MemoryError::Unavailable);
        }
        proposal.validate_shape()?;
        let key = Self::chunk_key(job, input)?;
        let body = serde_json::to_string(proposal).map_err(persistence)?;
        self.writer.command(&spec(format!("mem:import-chunk:{key}"),&body,&input.epochs),||{
            if live()&&(self.gate)(&job.source,&job.source_revision){Ok(())}else{Err(StorageError::Rejected("memory-import-revoked".into()))}
        },|tx|{
            // A model result is immutable at this key, even across cold retries.
            let active=tx.query_row("SELECT count(*) FROM mem_import_jobs WHERE item_id=?1 AND revision=?2",rusqlite::params![job.item.to_string(),job.revision as i64],|r|r.get::<_,u32>(0))?;
            if active!=1{return Err(StorageError::Conflict);}
            let (count,bytes)=tx.query_row("SELECT count(*),coalesce(sum(length(cast(proposal_json as blob))),0) FROM mem_import_chunks",[],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,i64>(1)?)))?;
            if count>=8192||bytes+body.len() as i64>64*1024*1024{return Err(StorageError::Rejected("memory-import-recovery-full".into()));}
            tx.execute("INSERT INTO mem_import_chunks VALUES(?1,?2,?3,?4,?5)",rusqlite::params![key,job.item.to_string(),job.source.idempotency_key(),job.source_revision.revision_id.to_string(),body])?;
            Ok(serde_json::json!(true))
        }).map_err(persistence)?;
        Ok(())
    }
}
impl MemoryRepository {
    pub(crate) fn cleanup_import_jobs(
        &self,
        request: &LifecycleCommand,
    ) -> Result<(), DomainError> {
        let error = || DomainError {
            code: ErrorCode::Internal,
            message_key: "memory.import_jobs.cleanup".into(),
            retryable: true,
            trace_id: request.operation_id,
            field: None,
        };
        let installed=self.reader.query(|c|c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='mem_import_jobs'",[],|r|r.get::<_,u32>(0))).map_err(|_|{let mut e=error();e.message_key.push_str(".schema");e})?;
        if installed == 0 {
            return Ok(());
        }
        let keys = request
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let affected = self
            .evidence
            .lifecycle_affected(&request.targets)
            .map_err(|_| {let mut e=error();e.message_key.push_str(".affected");e})?;
        let revisions = affected
            .revision_ids()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        self.writer.command(&spec(format!("mem:import-jobs:purge:{}",request.operation_id),&serde_json::to_string(request).map_err(|_|error())?,&request.scope.epochs),||self.check_lifecycle(request).map_err(|_|StorageError::Rejected("memory-lifecycle-authority".into())),|tx|{
            // ModuleWriter permits MEM tables only, including reads. Bind
            // bounded IN lists rather than reading the json_each virtual table.
            for table in ["mem_import_chunks","mem_import_jobs"]{
                for (column,values) in [("source_key",&keys),("source_revision",&revisions)]{
                    for chunk in values.chunks(256){
                        let placeholders=std::iter::repeat_n("?",chunk.len()).collect::<Vec<_>>().join(",");
                        tx.execute(&format!("DELETE FROM {table} WHERE {column} IN ({placeholders})"),rusqlite::params_from_iter(chunk))?;
                    }
                }
            }
            Ok(serde_json::json!(true))
        }).map_err(|failure|{let mut e=error();e.message_key.push_str(match failure{StorageError::Sqlite(_)=>".sqlite",StorageError::Rejected(_)=>".authority",StorageError::Conflict=>".conflict",_=>".storage"});e})?;
        Ok(())
    }
}
