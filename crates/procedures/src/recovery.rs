//! Authenticated method knowledge and receiving-side review.
use crate::{
    examples::instance_key,
    lifecycle::{ProcedureLifecycle, example_references, procedure_references, references_allowed},
    *,
};
use memoweave_domain::{
    ports::{LifecycleCommand, PortableKind, PortableObject},
    *,
};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, InitialRevision, Migration, ReadView, StorageError, TxContext,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RECOVERY_TABLES: &str = "SELECT count(*) FROM sqlite_master
    WHERE type='table' AND name IN ('prc_recovered_examples','prc_method_review_required')";

pub fn procedure_recovery_migration() -> Migration {
    Migration {
        owner: "PRC",
        version: 5,
        tables: &["prc_recovered_examples", "prc_method_review_required"],
        sql: "CREATE TABLE prc_recovered_examples(example_id TEXT PRIMARY KEY, body_sha256 TEXT NOT NULL);
              CREATE TABLE prc_method_review_required(method_id TEXT PRIMARY KEY);",
    }
}

fn has_storage(reader: &ReadView) -> Result<bool, ProcedureError> {
    match reader.query(|db| db.query_row(RECOVERY_TABLES, [], |row| row.get::<_, i64>(0))) {
        Ok(0) => Ok(false),
        Ok(2) => Ok(true),
        _ => Err(ProcedureError::Persistence),
    }
}

pub(crate) fn restored_example_hash(
    reader: &ReadView,
    id: EntityId,
) -> Result<Option<String>, ProcedureError> {
    if !has_storage(reader)? {
        return Ok(None);
    }
    reader
        .query(|db| {
            db.query_map(
                "SELECT body_sha256 FROM prc_recovered_examples WHERE example_id=?1",
                [id.to_string()],
                |row| row.get::<_, String>(0),
            )
        })
        .map(|mut rows| rows.pop())
        .map_err(|_| ProcedureError::Persistence)
}

pub(crate) fn review_required(reader: &ReadView, id: EntityId) -> Result<bool, ProcedureError> {
    if !has_storage(reader)? {
        return Ok(false);
    }
    reader
        .query(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM prc_method_review_required WHERE method_id=?1)",
                [id.to_string()],
                |row| row.get::<_, bool>(0),
            )
        })
        .map_err(|_| ProcedureError::Persistence)
}

pub(crate) fn digest(value: &impl Serialize) -> Result<String, ProcedureError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| ProcedureError::Invalid)?)
    ))
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcedureRecoveryControl {
    examples: BTreeMap<EntityId, String>,
    candidates: BTreeMap<EntityId, CandidateProof>,
    methods: BTreeMap<EntityId, MethodHead>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateProof {
    revision: RevisionRef,
    operation: JobId,
    epochs: Epochs,
    model_identity: String,
    independent: u32,
    dependencies: Vec<ExampleDependency>,
    fingerprint: String,
    body_sha256: String,
    unadopted: bool,
}

impl CandidateProof {
    fn from_record(record: &StoredCandidate, unadopted: bool) -> Result<Self, ProcedureError> {
        Ok(Self {
            revision: record.result.candidate.revision.clone(),
            operation: record.operation,
            epochs: record.result.processing_epochs.clone(),
            model_identity: record.result.model_identity.clone(),
            independent: record.result.independent_executed_instances,
            dependencies: record.dependencies.clone(),
            fingerprint: record.fingerprint.clone(),
            body_sha256: digest(record)?,
            unadopted,
        })
    }
    fn decode(&self, procedure: Procedure) -> Result<StoredCandidate, ProcedureError> {
        if procedure.revision != self.revision {
            return Err(ProcedureError::Invalid);
        }
        let record = StoredCandidate {
            operation: self.operation,
            result: MethodExtractionResult {
                candidate: procedure,
                examples: self
                    .dependencies
                    .iter()
                    .map(|dependency| dependency.example)
                    .collect(),
                independent_executed_instances: self.independent,
                model_identity: self.model_identity.clone(),
                processing_epochs: self.epochs.clone(),
            },
            dependencies: self.dependencies.clone(),
            fingerprint: self.fingerprint.clone(),
        };
        if digest(&record)? != self.body_sha256 {
            return Err(ProcedureError::Stale);
        }
        Ok(record)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodHead {
    current: Option<RevisionRef>,
    revisions: BTreeMap<RevisionId, MethodProof>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodProof {
    candidate: EntityId,
    independently_authored: bool,
    operation: JobId,
    epochs: Epochs,
    input_hash: String,
    body_sha256: String,
}

impl ProcedureRecoveryControl {
    pub fn is_empty(&self) -> bool {
        self.examples.is_empty() && self.candidates.is_empty() && self.methods.is_empty()
    }
    pub fn is_unadopted(&self, id: EntityId) -> bool {
        self.candidates
            .get(&id)
            .is_some_and(|proof| proof.unadopted)
    }

    pub fn collect(
        port: &ProcedureLifecycle,
        command: &LifecycleCommand,
        allowed: impl Fn(EntityId) -> bool,
        event: impl Fn(EntityId) -> bool,
    ) -> Result<Self, ProcedureError> {
        let scope = UseScope::LongTerm;
        let epochs = &command.scope.epochs;
        let targets = command
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let selected = |refs: &[&memoweave_ingestion::EvidenceRef]| {
            !refs.is_empty()
                && refs
                    .iter()
                    .all(|e| targets.contains(&e.source.idempotency_key()))
        };
        let rows = port.rows()?;
        let adopted = rows
            .methods
            .iter()
            .map(|row| row.procedure.revision.entity_id)
            .collect::<BTreeSet<_>>();
        let mut control = Self::default();
        let mut examples = BTreeMap::new();
        for example in rows.examples {
            if allowed(example.id)
                && selected(&example_references(&example.input))
                && port
                    .examples
                    .validate_recovered_example(&example, epochs, &event)
                    .is_ok()
            {
                control.examples.insert(example.id, digest(&example)?);
                examples.insert(example.id, example);
            }
        }
        for candidate in rows.candidates {
            let procedure = &candidate.result.candidate;
            let id = procedure.revision.entity_id;
            if procedure.draft.use_scope == scope
                && allowed(id)
                && selected(&procedure_references(procedure))
                && verify_candidate(&port.examples, &candidate, &examples).is_ok()
            {
                control.candidates.insert(
                    id,
                    CandidateProof::from_record(&candidate, !adopted.contains(&id))?,
                );
            }
        }
        for record in rows.methods {
            let id = record.procedure.revision.entity_id;
            if record.procedure.draft.use_scope != scope
                || !allowed(id)
                || !selected(&procedure_references(&record.procedure))
                || !record.independently_authored
                    && !control.candidates.contains_key(&record.candidate)
                || validate_method(&port.methods, &record, epochs).is_err()
            {
                continue;
            }
            let head = control.methods.entry(id).or_insert_with(|| MethodHead {
                current: rows
                    .heads
                    .get(&id)
                    .map(|row| row.procedure.revision.clone()),
                revisions: BTreeMap::new(),
            });
            let input_hash = port
                .methods
                .reader
                .query(|db| {
                    db.query_row(
                        "SELECT input_hash FROM prc_method_revisions WHERE operation=?1",
                        [record.operation.to_string()],
                        |row| row.get::<_, String>(0),
                    )
                })
                .map_err(|_| ProcedureError::Persistence)?;
            head.revisions.insert(
                record.procedure.revision.revision_id,
                MethodProof {
                    candidate: record.candidate,
                    independently_authored: record.independently_authored,
                    operation: record.operation,
                    epochs: record.epochs.clone(),
                    input_hash,
                    body_sha256: digest(&record)?,
                },
            );
        }
        Ok(control)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivedExample {
    schema_version: u32,
    example: ExampleRecord,
    restored_execution_authority: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivedCandidate {
    schema_version: u32,
    candidate: Procedure,
    example_dependencies: Vec<ExampleDependency>,
    model_identity: String,
    requires_review_after_restore: bool,
    restored_execution_authority: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivedMethod {
    schema_version: u32,
    procedure: Procedure,
    candidate: Option<EntityId>,
    #[serde(default)]
    candidate_snapshot: Option<Procedure>,
    requires_review_after_restore: bool,
    restored_execution_authority: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Archive {
    Example(Box<ArchivedExample>),
    Candidate(Box<ArchivedCandidate>),
    Method(Box<ArchivedMethod>),
}

#[derive(Default, Serialize)]
pub struct PreparedProcedures {
    examples: BTreeMap<EntityId, ExampleRecord>,
    candidates: BTreeMap<EntityId, StoredCandidate>,
    methods: BTreeMap<EntityId, BTreeMap<u64, (MethodRecord, String)>>,
    heads: BTreeMap<EntityId, u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProcedureRecoveryReceipt {
    pub examples: usize,
    pub candidates: usize,
    pub method_revisions: usize,
    pub methods_pending_review: usize,
    pub sequence: u64,
}

impl ProcedureLifecycle {
    pub fn prepare_recovery(
        &self,
        objects: impl IntoIterator<Item = PortableObject>,
        control: &ProcedureRecoveryControl,
        epochs: &Epochs,
        allowed: impl Fn(EntityId) -> bool,
        event: impl Fn(EntityId) -> bool,
    ) -> Result<PreparedProcedures, ProcedureError> {
        let mut prepared = PreparedProcedures::default();
        let mut candidates = BTreeMap::new();
        for object in objects {
            let id = object.revision.entity_id;
            if !allowed(id) {
                continue;
            }
            if object.module_id != "PRC" {
                return Err(ProcedureError::Invalid);
            }
            match (
                object.kind,
                serde_json::from_value(object.body).map_err(|_| ProcedureError::Invalid)?,
            ) {
                (PortableKind::ProcedureExample, Archive::Example(archived)) => {
                    let Some(expected) = control.examples.get(&id) else {
                        continue;
                    };
                    if archived.schema_version != 1
                        || archived.restored_execution_authority
                        || archived.example.id != id
                        || object.revision.number != 1
                        || object.revision.revision_id.as_uuid() != id.as_uuid()
                        || &digest(&archived.example)? != expected
                    {
                        return Err(ProcedureError::Invalid);
                    }
                    if self
                        .examples
                        .validate_recovered_example(&archived.example, epochs, &event)
                        .is_ok()
                        && prepared.examples.insert(id, archived.example).is_some()
                    {
                        return Err(ProcedureError::Invalid);
                    }
                }
                (PortableKind::Procedure, Archive::Candidate(archived)) => {
                    let Some(proof) = control.candidates.get(&id) else {
                        continue;
                    };
                    if !valid_version(
                        archived.schema_version,
                        archived.requires_review_after_restore,
                        archived.restored_execution_authority,
                    ) || archived.candidate.revision != object.revision
                        || archived.model_identity != proof.model_identity
                        || digest(&archived.example_dependencies)? != digest(&proof.dependencies)?
                    {
                        return Err(ProcedureError::Invalid);
                    }
                    add_candidate(&mut candidates, proof.decode(archived.candidate)?)?;
                }
                (PortableKind::Procedure, Archive::Method(archived)) => {
                    let Some(proof) = control
                        .methods
                        .get(&id)
                        .and_then(|m| m.revisions.get(&object.revision.revision_id))
                    else {
                        continue;
                    };
                    if !valid_version(
                        archived.schema_version,
                        archived.requires_review_after_restore,
                        archived.restored_execution_authority,
                    ) || archived.procedure.revision != object.revision
                        || archived.candidate
                            != (!proof.independently_authored).then_some(proof.candidate)
                    {
                        return Err(ProcedureError::Invalid);
                    }
                    let record = MethodRecord {
                        procedure: archived.procedure,
                        operation: proof.operation,
                        epochs: proof.epochs.clone(),
                        independently_authored: proof.independently_authored,
                        candidate: proof.candidate,
                    };
                    if digest(&record)? != proof.body_sha256 {
                        return Err(ProcedureError::Invalid);
                    }
                    if validate_method(&self.methods, &record, epochs).is_err() {
                        continue;
                    }
                    if let Some(id) = archived.candidate
                        && let Some(candidate) = control.candidates.get(&id)
                    {
                        let procedure = archived.candidate_snapshot.or_else(|| {
                            // Existing archives already contain the real candidate as their first method revision.
                            (record.procedure.revision == candidate.revision)
                                .then(|| record.procedure.clone())
                        });
                        if let Some(procedure) = procedure {
                            add_candidate(&mut candidates, candidate.decode(procedure)?)?;
                        }
                    }
                    if prepared
                        .methods
                        .entry(id)
                        .or_default()
                        .insert(object.revision.number, (record, proof.input_hash.clone()))
                        .is_some()
                    {
                        return Err(ProcedureError::Invalid);
                    }
                }
                _ => return Err(ProcedureError::Invalid),
            }
        }
        candidates.retain(|id, record| {
            allowed(*id) && verify_candidate(&self.examples, record, &prepared.examples).is_ok()
        });
        prepared.candidates = candidates;
        prepared.methods.retain(|id, revisions| {
            revisions.retain(|_, (record, _)| {
                record.independently_authored || prepared.candidates.contains_key(&record.candidate)
            });
            if let Some(current) = &control.methods[id].current
                && revisions
                    .get(&current.number)
                    .is_some_and(|(record, _)| record.procedure.revision == *current)
            {
                prepared.heads.insert(*id, current.number);
            }
            !revisions.is_empty()
        });
        Ok(prepared)
    }

    pub fn restore_candidate(
        &self,
        operation: RunId,
        prepared: &PreparedProcedures,
        epochs: &Epochs,
        live: impl Fn() -> bool,
        event: impl Fn(EntityId) -> bool,
    ) -> Result<ProcedureRecoveryReceipt, ProcedureError> {
        let allowed = || {
            live()
                && prepared.examples.values().all(|row| {
                    self.examples
                        .validate_recovered_example(row, epochs, &event)
                        .is_ok()
                })
                && prepared
                    .candidates
                    .values()
                    .all(|row| verify_candidate(&self.examples, row, &prepared.examples).is_ok())
                && prepared
                    .methods
                    .values()
                    .flat_map(|rows| rows.values())
                    .all(|(row, _)| validate_method(&self.methods, row, epochs).is_ok())
        };
        if !allowed() {
            return Err(ProcedureError::Unavailable);
        }
        let methods = prepared.methods.values().map(BTreeMap::len).sum();
        let sequence =
            if prepared.examples.is_empty() && prepared.candidates.is_empty() && methods == 0 {
                self.examples
                    .writer
                    .memory_seq()
                    .map_err(|_| ProcedureError::Persistence)?
            } else {
                let initial = prepared
                    .methods
                    .iter()
                    .map(|(id, rows)| InitialRevision {
                        entity_key: format!("method:{id}"),
                        revision: *rows.last_key_value().unwrap().0,
                    })
                    .collect::<Vec<_>>();
                self.examples
                    .writer
                    .restore_command(
                        &CommandSpec {
                            idempotency_key: format!("prc:restore:{operation}"),
                            input_hash: digest(prepared)?,
                            epochs: epochs.clone(),
                            compare_and_swap: vec![],
                        },
                        &initial,
                        || {
                            allowed().then_some(()).ok_or_else(|| {
                                StorageError::Rejected("procedure_restore_revoked".into())
                            })
                        },
                        |tx| prepared.insert(tx),
                    )
                    .map_err(|_| ProcedureError::Persistence)?
                    .memory_seq
            };
        Ok(ProcedureRecoveryReceipt {
            examples: prepared.examples.len(),
            candidates: prepared.candidates.len(),
            method_revisions: methods,
            methods_pending_review: prepared.heads.values().len(),
            sequence,
        })
    }
}

impl MethodRepository {
    pub fn archived_method_revision(
        &self,
        revision: &RevisionRef,
        epochs: &Epochs,
    ) -> Result<MethodRecord, ProcedureError> {
        let id = revision.entity_id;
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        let raw = self
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT body_json FROM prc_method_revisions WHERE method_id=?1 AND number=?2",
                    params![id.to_string(), i64::try_from(revision.number).unwrap_or(0)],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(|_| ProcedureError::Unavailable)?;
        let record: MethodRecord =
            serde_json::from_str(&raw).map_err(|_| ProcedureError::Persistence)?;
        if record.procedure.revision != *revision {
            return Err(ProcedureError::Stale);
        }
        validate_method(self, &record, epochs)?;
        if !record.independently_authored {
            self.examples
                .candidate(record.candidate, &UseScope::LongTerm, epochs)?;
        }
        self.allowed(id, &UseScope::LongTerm, epochs)?;
        Ok(record)
    }
}

fn validate_method(
    repo: &MethodRepository,
    record: &MethodRecord,
    epochs: &Epochs,
) -> Result<(), ProcedureError> {
    let procedure = &record.procedure;
    if procedure.draft.use_scope != UseScope::LongTerm
        || !references_allowed(&repo.reader, &procedure_references(procedure))
    {
        return Err(ProcedureError::Unavailable);
    }
    repo.allowed(procedure.revision.entity_id, &UseScope::LongTerm, epochs)?;
    procedure.validate(&*repo.resolver)
}

fn verify_candidate(
    repo: &ExampleRepository,
    record: &StoredCandidate,
    examples: &BTreeMap<EntityId, ExampleRecord>,
) -> Result<(), ProcedureError> {
    repo.validate_recovered_candidate(record, |id, _| {
        examples
            .get(&id)
            .cloned()
            .ok_or(ProcedureError::Unavailable)
    })
}

fn add_candidate(
    candidates: &mut BTreeMap<EntityId, StoredCandidate>,
    record: StoredCandidate,
) -> Result<(), ProcedureError> {
    let id = record.result.candidate.revision.entity_id;
    if let Some(previous) = candidates.get(&id) {
        if digest(previous)? != digest(&record)? {
            return Err(ProcedureError::Stale);
        }
    } else {
        candidates.insert(id, record);
    }
    Ok(())
}

fn valid_version(schema: u32, review: bool, executable: bool) -> bool {
    schema == 1 && review && !executable
}

impl PreparedProcedures {
    fn insert(&self, tx: &TxContext<'_>) -> memoweave_storage::Result<serde_json::Value> {
        let scope = encoded(&UseScope::LongTerm)?;
        for (id, row) in &self.examples {
            let key = instance_key(&UseScope::LongTerm, &row.logical_instance)
                .map_err(|_| StorageError::Conflict)?;
            tx.execute(
                "INSERT INTO prc_examples VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    key,
                    id.to_string(),
                    encoded(&row.kind)?,
                    scope,
                    encoded(row)?,
                    row.fingerprint
                ],
            )?;
            tx.execute(
                "INSERT INTO prc_recovered_examples VALUES(?1,?2)",
                params![
                    id.to_string(),
                    digest(row).map_err(|_| StorageError::Conflict)?
                ],
            )?;
        }
        for (id, row) in &self.candidates {
            tx.execute(
                "INSERT INTO prc_candidates VALUES(?1,?2,?3,?4,?5)",
                params![
                    row.operation.to_string(),
                    id.to_string(),
                    scope,
                    encoded(row)?,
                    row.fingerprint
                ],
            )?;
        }
        for (id, rows) in &self.methods {
            for (number, (row, input_hash)) in rows {
                tx.execute(
                    "INSERT INTO prc_method_revisions VALUES(?1,?2,?3,?4,?5)",
                    params![
                        id.to_string(),
                        *number as i64,
                        row.operation.to_string(),
                        input_hash,
                        encoded(row)?
                    ],
                )?;
            }
        }
        for (id, number) in &self.heads {
            tx.execute(
                "INSERT INTO prc_method_heads VALUES(?1,?2,?3)",
                params![id.to_string(), *number as i64, scope],
            )?;
            tx.execute(
                "INSERT INTO prc_method_review_required VALUES(?1)",
                [id.to_string()],
            )?;
        }
        tx.emit(
            "procedure.restore.committed",
            json!({"review_required": self.heads.len()}),
        )?;
        Ok(json!(true))
    }
}

fn encoded(value: &impl Serialize) -> memoweave_storage::Result<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Conflict)
}
