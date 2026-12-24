//! Immutable, source-checked examples. The Root attests whether an actual run,
//! a template view or an explanation was observed; a model cannot attest this.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;
#[path = "candidate_store.rs"]
mod candidates;
pub use candidates::*;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExampleKind {
    ExecutedNormal,
    ExecutedException,
    TemplateOnly,
    Explanation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleInput {
    pub operation: JobId,
    pub event_ids: Vec<EntityId>,
    pub evidence: Vec<EvidenceRef>,
    pub parameters: Vec<BoundParameter>,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
/// No Deserialize: only an owner adapter can produce execution attestation.
#[derive(Debug, Clone)]
pub struct ExampleWitness {
    pub logical_instance: String,
    pub kind: ExampleKind,
    pub occurred: OccurrenceTime,
    /// Only a Root-verified native attempt may attest an exception before a
    /// work result event exists. This is an authority output, not an IPC field.
    pub native_attempt: Option<RunId>,
}
pub type ExampleAuthority =
    Arc<dyn Fn(&ExampleInput) -> Result<ExampleWitness, ProcedureError> + Send + Sync>;
pub type ExampleGate = Arc<dyn Fn(&ExampleInput) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExampleRecord {
    pub id: EntityId,
    pub input: ExampleInput,
    pub logical_instance: String,
    pub kind: ExampleKind,
    pub occurred: OccurrenceTime,
    pub recorded_at: TimeMark,
    pub fingerprint: String,
}
pub fn migration() -> Migration {
    Migration {
        owner: "PRC",
        version: 1,
        tables: &["prc_examples"],
        sql: "CREATE TABLE prc_examples(instance_key TEXT PRIMARY KEY,example_id TEXT NOT NULL UNIQUE,kind TEXT NOT NULL,scope_json TEXT NOT NULL,body_json TEXT NOT NULL,fingerprint TEXT NOT NULL);",
    }
}
fn encoded(value: &impl Serialize) -> Result<String, ProcedureError> {
    serde_json::to_string(value).map_err(|_| ProcedureError::Invalid)
}
pub(crate) fn instance_key(
    scope: &UseScope,
    logical_instance: &str,
) -> Result<String, ProcedureError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(encoded(&(scope, logical_instance))?)
    ))
}
fn example_fingerprint(
    input: &ExampleInput,
    logical: &str,
    kind: &ExampleKind,
    occurred: &OccurrenceTime,
) -> Result<String, ProcedureError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(encoded(&(
            logical,
            kind,
            occurred,
            &input.event_ids,
            &input.evidence,
            &input.parameters,
            &input.use_scope,
        ))?)
    ))
}

fn valid_logical_instance(logical: &str) -> bool {
    !logical.is_empty()
        && logical.len() <= 256
        && logical
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

pub type RecoveredExampleEventGate = Arc<dyn Fn(EntityId, &Epochs) -> bool + Send + Sync>;

pub struct ExampleRepository {
    pub(crate) writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) resolver: Arc<dyn EvidenceResolver>,
    authority: ExampleAuthority,
    gate: ExampleGate,
    clock: Arc<dyn Fn() -> TimeMark + Send + Sync>,
    restored_event: Option<RecoveredExampleEventGate>,
    pub(crate) read_only: bool,
    pub(crate) temporary: Mutex<BTreeMap<RunId, BTreeMap<String, ExampleRecord>>>,
    pub(crate) temporary_candidates: Mutex<BTreeMap<RunId, BTreeMap<JobId, StoredCandidate>>>,
}
impl ExampleRepository {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        resolver: Arc<dyn EvidenceResolver>,
        authority: ExampleAuthority,
        gate: ExampleGate,
        clock: Arc<dyn Fn() -> TimeMark + Send + Sync>,
    ) -> Self {
        Self {
            writer,
            reader,
            resolver,
            authority,
            gate,
            clock,
            restored_event: None,
            read_only: false,
            temporary: Mutex::new(BTreeMap::new()),
            temporary_candidates: Mutex::new(BTreeMap::new()),
        }
    }
    pub fn with_restored_event_gate(mut self, gate: RecoveredExampleEventGate) -> Self {
        self.restored_event = Some(gate);
        self
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    fn validate_input(&self, input: &ExampleInput) -> Result<(), ProcedureError> {
        if !crate::lifecycle::references_allowed(
            &self.reader,
            &crate::lifecycle::example_references(input),
        ) {
            return Err(ProcedureError::Unavailable);
        }
        if !(self.gate)(input)
            || input.epochs.validate().is_err()
            || input.event_ids.len() > 64
            || input.evidence.is_empty()
            || input.evidence.len() > 32
            || input.parameters.len() > 32
        {
            return Err(ProcedureError::Unavailable);
        }
        let mut keys = BTreeSet::new();
        for p in &input.parameters {
            p.value.validate()?;
            if p.key.is_empty()
                || p.key.len() > 64
                || !p
                    .key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || !keys.insert(&p.key)
            {
                return Err(ProcedureError::Invalid);
            }
        }
        if input
            .event_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != input.event_ids.len()
        {
            return Err(ProcedureError::Invalid);
        }
        for p in &input.parameters {
            if let ParameterValue::FileReference { value } = &p.value {
                let resolved = self
                    .resolver
                    .resolve(value, &input.use_scope)
                    .map_err(|_| ProcedureError::Unavailable)?;
                if resolved.current_revision != value.source_revision {
                    return Err(ProcedureError::Stale);
                }
            }
        }
        for evidence in &input.evidence {
            evidence.validate().map_err(|_| ProcedureError::Invalid)?;
            let resolved = self
                .resolver
                .resolve(evidence, &input.use_scope)
                .map_err(|_| ProcedureError::Unavailable)?;
            if resolved.current_revision != evidence.source_revision
                || resolved.exact_text.is_none()
            {
                return Err(ProcedureError::Stale);
            }
        }
        Ok(())
    }

    fn checked(
        &self,
        input: &ExampleInput,
    ) -> Result<(ExampleWitness, String, String), ProcedureError> {
        self.validate_input(input)?;
        let witness = (self.authority)(input)?;
        if !valid_logical_instance(&witness.logical_instance) {
            return Err(ProcedureError::Invalid);
        }
        if input.event_ids.is_empty()
            && (witness.kind == ExampleKind::ExecutedNormal
                || (witness.kind == ExampleKind::ExecutedException
                    && witness.native_attempt.is_none_or(|attempt| {
                        witness.logical_instance != format!("native-preparation:{attempt}")
                    })))
        {
            return Err(ProcedureError::Invalid);
        }
        witness
            .occurred
            .validate()
            .map_err(|_| ProcedureError::Invalid)?;
        let key = instance_key(&input.use_scope, &witness.logical_instance)?;
        let hash = example_fingerprint(
            input,
            &witness.logical_instance,
            &witness.kind,
            &witness.occurred,
        )?;
        Ok((witness, key, hash))
    }

    pub(crate) fn validate_recovered_example(
        &self,
        record: &ExampleRecord,
        epochs: &Epochs,
        event: impl Fn(EntityId) -> bool,
    ) -> Result<(), ProcedureError> {
        let mut input = record.input.clone();
        input.epochs = epochs.clone();
        self.validate_input(&input)?;
        if input.use_scope != UseScope::LongTerm
            || !crate::lifecycle::object_allowed(&self.reader, record.id)
            || !input.event_ids.iter().copied().all(event)
            || !valid_logical_instance(&record.logical_instance)
            || input.event_ids.is_empty() && record.kind == ExampleKind::ExecutedNormal
            || record.recorded_at.validate().is_err()
            || record.occurred.validate().is_err()
            || example_fingerprint(
                &input,
                &record.logical_instance,
                &record.kind,
                &record.occurred,
            )? != record.fingerprint
        {
            return Err(ProcedureError::Stale);
        }
        Ok(())
    }
    fn existing(
        &self,
        key: &str,
        scope: &UseScope,
    ) -> Result<Option<ExampleRecord>, ProcedureError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .get(run_id)
                .and_then(|rows| rows.get(key))
                .cloned());
        }
        let row = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json FROM prc_examples WHERE instance_key=?1",
                    [key],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| ProcedureError::Persistence)?;
        row.first()
            .map(|raw| serde_json::from_str(raw).map_err(|_| ProcedureError::Persistence))
            .transpose()
    }
    pub fn by_instance(
        &self,
        logical_instance: &str,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<Option<ExampleRecord>, ProcedureError> {
        if logical_instance.is_empty() || logical_instance.len() > 256 || epochs.validate().is_err()
        {
            return Err(ProcedureError::Invalid);
        }
        let key = instance_key(scope, logical_instance)?;
        let Some(record) = self.existing(&key, scope)? else {
            return Ok(None);
        };
        self.get(record.id, scope, epochs).map(Some)
    }

    pub fn record(&self, input: ExampleInput) -> Result<ExampleRecord, ProcedureError> {
        self.record_guarded(input, &|| true)
    }

    pub fn record_guarded(
        &self,
        input: ExampleInput,
        live: &dyn Fn() -> bool,
    ) -> Result<ExampleRecord, ProcedureError> {
        if self.read_only || !live() {
            return Err(ProcedureError::Unavailable);
        }
        let (witness, key, hash) = self.checked(&input)?;
        if let Some(old) = self.existing(&key, &input.use_scope)? {
            if old.fingerprint != hash {
                return Err(ProcedureError::Stale);
            }
            self.checked(&old.input)?;
            if !live() {
                return Err(ProcedureError::Unavailable);
            }
            return Ok(old);
        }
        let at = (self.clock)();
        at.validate().map_err(|_| ProcedureError::Invalid)?;
        let record = ExampleRecord {
            id: EntityId::new(),
            input: input.clone(),
            logical_instance: witness.logical_instance,
            kind: witness.kind,
            occurred: witness.occurred,
            recorded_at: at,
            fingerprint: hash.clone(),
        };
        if let UseScope::RunOnly { run_id } = input.use_scope {
            let mut runs = self
                .temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?;
            if runs.len() >= 64 && !runs.contains_key(&run_id) {
                return Err(ProcedureError::Unavailable);
            }
            let run = runs.entry(run_id).or_default();
            if run.len() >= 512 {
                return Err(ProcedureError::Unavailable);
            }
            self.checked(&input)?;
            if !live() {
                return Err(ProcedureError::Unavailable);
            }
            if let Some(old) = run.get(&key) {
                if old.fingerprint != hash {
                    return Err(ProcedureError::Stale);
                }
                return Ok(old.clone());
            }
            run.insert(key, record.clone());
            return Ok(record);
        }
        let body = Zeroizing::new(encoded(&record)?);
        self.writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("prc:example:{key}:{}", input.operation),
                    input_hash: hash.clone(),
                    epochs: input.epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    self.checked(&input)
                        .and_then(|(_, k, h)| {
                            if k == key && h == hash && live() {
                                Ok(())
                            } else {
                                Err(ProcedureError::Stale)
                            }
                        })
                        .map_err(|_| {
                            memoweave_storage::StorageError::Rejected(
                                "method_example_changed".into(),
                            )
                        })
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO prc_examples VALUES(?1,?2,?3,?4,?5,?6)",
                        rusqlite::params![
                            key,
                            record.id.to_string(),
                            encoded(&record.kind).map_err(|_| {
                                memoweave_storage::StorageError::Rejected(
                                    "method_example_encoding".into(),
                                )
                            })?,
                            encoded(&input.use_scope).map_err(|_| {
                                memoweave_storage::StorageError::Rejected(
                                    "method_example_encoding".into(),
                                )
                            })?,
                            &*body,
                            hash
                        ],
                    )?;
                    Ok(serde_json::json!({"id":record.id}))
                },
            )
            .map_err(|_| ProcedureError::Persistence)?;
        self.checked(&input)?;
        self.existing(&key, &input.use_scope)?
            .ok_or(ProcedureError::Persistence)
    }
    pub fn get(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<ExampleRecord, ProcedureError> {
        if !crate::lifecycle::object_allowed(&self.reader, id) {
            return Err(ProcedureError::Unavailable);
        }
        let record = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .get(run_id)
                .and_then(|r| r.values().find(|e| e.id == id))
                .cloned()
                .ok_or(ProcedureError::Unavailable)?
        } else {
            let scope_json = encoded(scope)?;
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT body_json FROM prc_examples WHERE example_id=?1 AND scope_json=?2",
                        [id.to_string(), scope_json],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| ProcedureError::Persistence)?;
            serde_json::from_str(rows.first().ok_or(ProcedureError::Unavailable)?)
                .map_err(|_| ProcedureError::Persistence)?
        };
        if record.id != id || record.input.use_scope != *scope {
            return Err(ProcedureError::Stale);
        }
        if *scope == UseScope::LongTerm
            && let Some(hash) = crate::recovery::restored_example_hash(&self.reader, id)?
        {
            if crate::recovery::digest(&record)? != hash {
                return Err(ProcedureError::Stale);
            }
            self.validate_recovered_example(&record, epochs, |event| {
                self.restored_event
                    .as_ref()
                    .is_some_and(|gate| gate(event, epochs))
            })?;
            return Ok(record);
        }
        let mut current = record.input.clone();
        current.epochs = epochs.clone();
        let (_, _, hash) = self.checked(&current)?;
        if hash != record.fingerprint {
            return Err(ProcedureError::Stale);
        }
        Ok(record)
    }
    /// Page through executed long-term examples, reapplying their source and
    /// execution checks before exposing any row.
    pub fn executed_library(
        &self,
        after: Option<EntityId>,
        epochs: &Epochs,
    ) -> Result<(Vec<ExampleRecord>, Option<EntityId>), ProcedureError> {
        const PAGE: usize = 16;
        epochs.validate().map_err(|_| ProcedureError::Unavailable)?;
        let scope = UseScope::LongTerm;
        let scope_json = encoded(&scope)?;
        let normal = encoded(&ExampleKind::ExecutedNormal)?;
        let exception = encoded(&ExampleKind::ExecutedException)?;
        let after = after.map(|id| id.to_string()).unwrap_or_default();
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT example_id FROM prc_examples WHERE scope_json=?1 AND kind IN (?2,?3)
                     AND example_id>?4 ORDER BY example_id LIMIT ?5",
                    rusqlite::params![scope_json, normal, exception, after, (PAGE + 1) as i64],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(|_| ProcedureError::Persistence)?;
        let mut entries = Vec::new();
        let mut last = None;
        for row in rows.iter().take(PAGE) {
            let id = serde_json::from_value(serde_json::Value::String(row.clone()))
                .map_err(|_| ProcedureError::Persistence)?;
            last = Some(id);
            match self.get(id, &scope, epochs) {
                Ok(record) => entries.push(record),
                Err(ProcedureError::Unavailable | ProcedureError::Stale) => {}
                Err(error) => return Err(error),
            }
        }
        Ok((entries, if rows.len() > PAGE { last } else { None }))
    }
    pub fn end_run(&self, run: RunId) -> Result<usize, ProcedureError> {
        let examples = self
            .temporary
            .lock()
            .map_err(|_| ProcedureError::Persistence)?
            .remove(&run)
            .map_or(0, |r| r.len());
        let candidates = self
            .temporary_candidates
            .lock()
            .map_err(|_| ProcedureError::Persistence)?
            .remove(&run)
            .map_or(0, |r| r.len());
        Ok(examples + candidates)
    }
}
