//! Method knowledge lifecycle. No execution capability or filesystem side effect.
use crate::*;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::{DependentTextImpact, EvidenceRef, WorkTextExpiryScope};
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration, ReadView, StorageError, TxContext};
use serde::de::DeserializeOwned;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
pub type ProcedureLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
pub fn lifecycle_migration() -> Migration {
    Migration {
        owner: "PRC",
        version: 4,
        tables: &[
            "prc_source_denials",
            "prc_retired_objects",
            "prc_lifecycle_operations",
        ],
        sql: "CREATE TABLE prc_source_denials(source_key TEXT PRIMARY KEY); CREATE TABLE prc_retired_objects(object_id TEXT PRIMARY KEY); CREATE TABLE prc_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL);",
    }
}
fn schema(reader: &ReadView) -> Option<i64> {
    reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('prc_source_denials','prc_retired_objects','prc_lifecycle_operations')",[],|r|r.get(0))).ok()
}
pub(crate) fn object_allowed(reader: &ReadView, id: EntityId) -> bool {
    match schema(reader) {
        Some(0) => true,
        Some(3) => reader
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM prc_retired_objects WHERE object_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .is_ok_and(|n| n == 0),
        _ => false,
    }
}
pub(crate) fn references_allowed(reader: &ReadView, refs: &[&EvidenceRef]) -> bool {
    match schema(reader) {
        Some(0) => true,
        Some(3) => refs.iter().all(|e| {
            reader
                .query(|db| {
                    db.query_row(
                        "SELECT COUNT(*) FROM prc_source_denials WHERE source_key=?1",
                        [e.source.idempotency_key()],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .is_ok_and(|n| n == 0)
        }),
        _ => false,
    }
}
pub(crate) fn example_references(input: &ExampleInput) -> Vec<&EvidenceRef> {
    input
        .evidence
        .iter()
        .chain(input.parameters.iter().filter_map(|p| match &p.value {
            ParameterValue::FileReference { value } => Some(value),
            _ => None,
        }))
        .collect()
}
pub(crate) fn procedure_references(p: &Procedure) -> Vec<&EvidenceRef> {
    p.draft
        .references()
        .into_iter()
        .chain(p.confirmation.iter().map(|c| &c.reference))
        .collect()
}
fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "procedure.lifecycle.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}
fn digest(v: &impl serde::Serialize) -> Result<String, serde_json::Error> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(v)?)))
}
pub(crate) struct Rows {
    pub(crate) examples: Vec<ExampleRecord>,
    pub(crate) candidates: Vec<StoredCandidate>,
    pub(crate) methods: Vec<MethodRecord>,
    pub(crate) heads: BTreeMap<EntityId, MethodRecord>,
}
#[derive(Default)]
struct Withdrawal {
    examples: BTreeSet<EntityId>,
    candidates: BTreeSet<EntityId>,
    methods: BTreeSet<EntityId>,
    retained_heads: BTreeMap<EntityId, u64>,
}
impl Withdrawal {
    fn retired(&self) -> BTreeSet<EntityId> {
        self.examples
            .union(&self.candidates)
            .chain(&self.methods)
            .copied()
            .filter(|id| !self.retained_heads.contains_key(id))
            .collect()
    }

    fn delete_objects(&self, tx: &TxContext<'_>) -> memoweave_storage::Result<()> {
        let recovery_tables = tx.query_row(crate::recovery::RECOVERY_TABLES, [], |row| {
            row.get::<_, i64>(0)
        })? == 2;
        for id in self.retired() {
            tx.execute(
                "INSERT OR IGNORE INTO prc_retired_objects VALUES(?1)",
                [id.to_string()],
            )?;
        }
        for id in &self.examples {
            tx.execute(
                "DELETE FROM prc_examples WHERE example_id=?1",
                [id.to_string()],
            )?;
            if recovery_tables {
                tx.execute(
                    "DELETE FROM prc_recovered_examples WHERE example_id=?1",
                    [id.to_string()],
                )?;
            }
        }
        // A retired adopted method also denies access to its original
        // candidate, which uses the same object ID.
        for id in self.candidates.union(&self.methods) {
            tx.execute(
                "DELETE FROM prc_candidates WHERE procedure_id=?1",
                [id.to_string()],
            )?;
        }
        for id in &self.methods {
            let key = id.to_string();
            tx.execute(
                "DELETE FROM prc_method_revisions WHERE method_id=?1",
                [&key],
            )?;
            tx.execute("DELETE FROM prc_method_heads WHERE method_id=?1", [&key])?;
            if recovery_tables {
                tx.execute(
                    "DELETE FROM prc_method_review_required WHERE method_id=?1",
                    [&key],
                )?;
            }
        }
        Ok(())
    }
}
pub struct ProcedureLifecycle {
    pub(crate) examples: Arc<ExampleRepository>,
    pub(crate) methods: Arc<MethodRepository>,
    gate: ProcedureLifecycleGate,
    serial: Mutex<()>,
}
impl ProcedureLifecycle {
    pub fn new(
        examples: Arc<ExampleRepository>,
        methods: Arc<MethodRepository>,
        gate: ProcedureLifecycleGate,
    ) -> Self {
        Self {
            examples,
            methods,
            gate,
            serial: Mutex::new(()),
        }
    }
    fn ready(&self) -> bool {
        Arc::ptr_eq(&self.examples, &self.methods.examples)
            && schema(&self.examples.reader) == Some(3)
    }
    fn check(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if !self.ready()
            || !(self.gate)(c)
            || c.artifacts != LifecycleArtifacts::AllArtifacts
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
        {
            Err(error(c))
        } else {
            Ok(())
        }
    }
    fn read<T: DeserializeOwned>(&self, sql: &str) -> Result<Vec<T>, ProcedureError> {
        let raw = self
            .examples
            .reader
            .query(|db| db.query_map(sql, [], |r| r.get::<_, String>(0)))
            .map_err(|_| ProcedureError::Persistence)?;
        if raw.len() > 10000 || raw.iter().map(String::len).sum::<usize>() > 64 * 1024 * 1024 {
            return Err(ProcedureError::Persistence);
        }
        raw.iter()
            .map(|s| serde_json::from_str(s).map_err(|_| ProcedureError::Persistence))
            .collect()
    }
    pub(crate) fn rows(&self) -> Result<Rows, ProcedureError> {
        Ok(Rows {
            examples: self
                .read("SELECT body_json FROM prc_examples ORDER BY example_id LIMIT 10001")?,
            candidates: self
                .read("SELECT body_json FROM prc_candidates ORDER BY procedure_id LIMIT 10001")?,
            methods: self.read(
                "SELECT body_json FROM prc_method_revisions ORDER BY method_id,number LIMIT 10001",
            )?,
            heads: self
                .read::<MethodRecord>(
                    "SELECT v.body_json FROM prc_method_heads h JOIN prc_method_revisions v
                     ON v.method_id=h.method_id AND v.number=h.number ORDER BY h.method_id LIMIT 10001",
                )?
                .into_iter()
                .map(|row| (row.procedure.revision.entity_id, row))
                .collect(),
        })
    }
    fn affected(&self, c: &LifecycleCommand, rows: &Rows) -> Result<Withdrawal, DomainError> {
        let a = self
            .examples
            .resolver
            .lifecycle_affected(&c.targets)
            .map_err(|_| error(c))?;
        let hit = |e: &EvidenceRef| c.targets.contains(&e.source) || a.includes(e);
        let (mut plan, revisions) = Self::withdrawal(rows, &hit, true);
        plan.methods = revisions.into_iter().map(|(id, _)| id).collect();
        plan.methods.retain(|id| {
            let Some(head) = rows.heads.get(id) else {
                return true;
            };
            let current = &head.procedure;
            let references = procedure_references(current);
            let keep = head.independently_authored
                && current.state == ProcedureState::Confirmed
                && !references.iter().any(|e| hit(e))
                && references_allowed(&self.examples.reader, &references);
            if keep {
                plan.retained_heads.insert(*id, current.revision.number);
            }
            !keep
        });
        Ok(plan)
    }

    fn withdrawal(
        rows: &Rows,
        hit: &impl Fn(&EvidenceRef) -> bool,
        include_stale_dependencies: bool,
    ) -> (Withdrawal, BTreeSet<(EntityId, u64)>) {
        let examples = rows
            .examples
            .iter()
            .map(|e| (e.id, e))
            .collect::<BTreeMap<_, _>>();
        let mut plan = Withdrawal {
            examples: rows
                .examples
                .iter()
                .filter(|e| example_references(&e.input).into_iter().any(hit))
                .map(|e| e.id)
                .collect(),
            ..Withdrawal::default()
        };
        for candidate in &rows.candidates {
            if procedure_references(&candidate.result.candidate)
                .into_iter()
                .any(hit)
                || candidate.dependencies.iter().any(|d| {
                    plan.examples.contains(&d.example)
                        || (include_stale_dependencies
                            && examples
                                .get(&d.example)
                                .is_none_or(|e| e.fingerprint != d.fingerprint))
                })
            {
                plan.candidates
                    .insert(candidate.result.candidate.revision.entity_id);
            }
        }
        let candidates = rows
            .candidates
            .iter()
            .map(|c| c.result.candidate.revision.entity_id)
            .collect::<BTreeSet<_>>();
        let revisions = rows
            .methods
            .iter()
            .filter(|method| {
                procedure_references(&method.procedure).into_iter().any(hit)
                    || (!method.independently_authored
                        && (plan.candidates.contains(&method.candidate)
                            || (include_stale_dependencies
                                && !candidates.contains(&method.candidate))))
            })
            .map(|m| (m.procedure.revision.entity_id, m.procedure.revision.number))
            .collect();
        (plan, revisions)
    }

    /// Retire method knowledge whose exact text evidence expired. If the current
    /// revision has independent evidence, keep its still-supported history.
    pub fn expire_text_if_due(
        &self,
        targets: &[(SourceRef, i64, &[DependentTextImpact])],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), ProcedureError> {
        let scope = WorkTextExpiryScope::new(targets).map_err(|_| ProcedureError::Invalid)?;
        if epochs.validate().is_err() {
            return Err(ProcedureError::Invalid);
        }
        let _serial = self
            .serial
            .lock()
            .map_err(|_| ProcedureError::Persistence)?;
        if !self.ready() || !due() {
            return Err(ProcedureError::Unavailable);
        }
        let writer = &self.examples.writer;
        let memory_seq = writer
            .memory_seq()
            .map_err(|_| ProcedureError::Persistence)?;
        let rows = self.rows()?;
        let (mut plan, mut history) = Self::withdrawal(&rows, &|e| scope.affects(e), false);
        for (id, head) in rows.heads {
            let number = head.procedure.revision.number;
            if history.contains(&(id, number)) {
                plan.methods.insert(id);
            } else if plan.candidates.contains(&id) {
                // An adopted method shares the candidate ID. Its current
                // independent definition must remain readable.
                plan.retained_heads.insert(id, number);
            }
        }
        history.retain(|(id, _)| !plan.methods.contains(id));
        if plan.examples.is_empty()
            && plan.candidates.is_empty()
            && plan.methods.is_empty()
            && history.is_empty()
        {
            if !due()
                || writer
                    .memory_seq()
                    .map_err(|_| ProcedureError::Persistence)?
                    != memory_seq
            {
                return Err(ProcedureError::Stale);
            }
            return Ok(());
        }
        let input_hash = digest(&(targets, memory_seq)).map_err(|_| ProcedureError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!("prc:text-expiry:{input_hash}"),
            input_hash,
            epochs,
            compare_and_swap: vec![],
        };
        writer.command_at_memory_seq(
            &spec,
            memory_seq,
            || due().then_some(()).ok_or_else(|| StorageError::Rejected("procedure_text_expiry_changed".into())),
            |tx| {
                plan.delete_objects(tx)?;
                for (id, revision) in &history {
                    let affected = tx.execute(
                        "DELETE FROM prc_method_revisions WHERE method_id=?1 AND number=?2
                         AND NOT EXISTS (SELECT 1 FROM prc_method_heads WHERE method_id=?1 AND number=?2)",
                        rusqlite::params![id.to_string(), *revision as i64],
                    )?;
                    if affected != 1 {
                        return Err(StorageError::Conflict);
                    }
                }
                Ok(json!(true))
            },
        ).map_err(|_| ProcedureError::Persistence)?;
        Ok(())
    }
    fn objects(&self, c: &LifecycleCommand) -> Result<Vec<PortableObject>, DomainError> {
        let rows = self.rows().map_err(|_| error(c))?;
        let selected = |refs: &[&EvidenceRef]| {
            !refs.is_empty()
                && refs.iter().all(|e| {
                    c.targets.contains(&e.source) && c.scope.allowed_sources.contains(&e.source)
                })
                && references_allowed(&self.examples.reader, refs)
        };
        let sources = |refs: Vec<&EvidenceRef>| {
            refs.into_iter()
                .map(|e| (e.source.idempotency_key(), e.source.clone()))
                .collect::<BTreeMap<_, _>>()
                .into_values()
                .collect::<Vec<_>>()
        };
        let mut objects = Vec::new();
        for e in &rows.examples {
            if e.input.use_scope != UseScope::LongTerm {
                return Err(error(c));
            }
            let refs = example_references(&e.input);
            if !selected(&refs) {
                continue;
            }
            let current = self
                .examples
                .get(e.id, &UseScope::LongTerm, &c.scope.epochs)
                .map_err(|_| error(c))?;
            if current.fingerprint != e.fingerprint {
                return Err(error(c));
            }
            // This is the actual immutable record UUID, not a freshly minted
            // export UUID. One immutable example has exactly one revision.
            let revision = RevisionRef {
                entity_id: e.id,
                revision_id: RevisionId::try_from(e.id.as_uuid()).map_err(|_| error(c))?,
                number: 1,
            };
            objects.push(PortableObject {
                module_id: "PRC".into(),
                kind: PortableKind::ProcedureExample,
                revision,
                sources: sources(refs),
                related_entities: e.input.event_ids.clone(),
                body: json!({"schema_version":1,"example":e,"restored_execution_authority":false}),
            });
        }
        let adopted = rows
            .methods
            .iter()
            .map(|m| m.procedure.revision.entity_id)
            .collect::<BTreeSet<_>>();
        for candidate in &rows.candidates {
            let p = &candidate.result.candidate;
            if p.draft.use_scope != UseScope::LongTerm {
                return Err(error(c));
            }
            if adopted.contains(&p.revision.entity_id) {
                continue;
            }
            let mut refs = procedure_references(p);
            for d in &candidate.dependencies {
                let e = rows
                    .examples
                    .iter()
                    .find(|e| e.id == d.example)
                    .ok_or_else(|| error(c))?;
                refs.extend(example_references(&e.input));
            }
            if !selected(&refs) {
                continue;
            }
            self.examples
                .candidate(p.revision.entity_id, &UseScope::LongTerm, &c.scope.epochs)
                .map_err(|_| error(c))?;
            objects.push(PortableObject{module_id:"PRC".into(),kind:PortableKind::Procedure,revision:p.revision.clone(),sources:sources(refs),related_entities:candidate.result.examples.clone(),body:json!({"schema_version":1,"candidate":p,"example_dependencies":candidate.dependencies,"model_identity":candidate.result.model_identity,"requires_review_after_restore":true,"restored_execution_authority":false})});
        }
        for m in &rows.methods {
            let p = &m.procedure;
            if p.draft.use_scope != UseScope::LongTerm {
                return Err(error(c));
            }
            let mut refs = procedure_references(p);
            let candidate_id = (!m.independently_authored).then_some(m.candidate);
            let candidate = candidate_id
                .map(|id| {
                    rows.candidates
                        .iter()
                        .find(|x| x.result.candidate.revision.entity_id == id)
                        .ok_or_else(|| error(c))
                })
                .transpose()?;
            if let Some(candidate) = candidate {
                for d in &candidate.dependencies {
                    let e = rows
                        .examples
                        .iter()
                        .find(|e| e.id == d.example)
                        .ok_or_else(|| error(c))?;
                    refs.extend(example_references(&e.input));
                }
            }
            if !selected(&refs) {
                continue;
            }
            self.methods
                .archived_method_revision(&p.revision, &c.scope.epochs)
                .map_err(|_| error(c))?;
            objects.push(PortableObject {
                module_id: "PRC".into(),
                kind: PortableKind::Procedure,
                revision: p.revision.clone(),
                sources: sources(refs),
                related_entities: candidate_id
                    .into_iter()
                    .chain(
                        candidate
                            .iter()
                            .flat_map(|c| c.dependencies.iter().map(|d| d.example)),
                    )
                    .collect(),
                body: json!({
                    "schema_version": 1, "procedure": p, "candidate": candidate_id,
                    "candidate_snapshot": candidate.map(|c| &c.result.candidate),
                    "requires_review_after_restore": true, "restored_execution_authority": false
                }),
            });
        }
        objects.sort_by_key(|o| o.revision.revision_id);
        if objects
            .iter()
            .map(|o| o.revision.revision_id)
            .collect::<BTreeSet<_>>()
            .len()
            != objects.len()
        {
            return Err(error(c));
        }
        Ok(objects)
    }
}
impl LifecycleParticipant for ProcedureLifecycle {
    fn module_id(&self) -> &'static str {
        "PRC"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let r = self.ready();
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: r,
            invalidate: r,
            cleanup: r,
            export: r,
            reassess: r,
            binary_only: false,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let rows = self.rows().map_err(|_| error(c))?;
        let affected = self.affected(c, &rows)?;
        let mut out = BTreeMap::new();
        for e in &rows.examples {
            if affected.examples.contains(&e.id) {
                out.insert(
                    e.id,
                    LifecycleDependency {
                        object_id: e.id,
                        revision: None,
                        sources: example_references(&e.input)
                            .iter()
                            .map(|e| e.source.clone())
                            .collect(),
                        canonical_groups: vec![],
                    },
                );
            }
        }
        let candidates = rows
            .candidates
            .iter()
            .map(|c| &c.result.candidate)
            .filter(|p| affected.candidates.contains(&p.revision.entity_id));
        let methods = rows.methods.iter().map(|m| &m.procedure).filter(|p| {
            let id = &p.revision.entity_id;
            affected.methods.contains(id)
                || affected
                    .retained_heads
                    .get(id)
                    .is_some_and(|n| *n != p.revision.number)
        });
        for p in candidates.chain(methods) {
            out.insert(
                p.revision.entity_id,
                LifecycleDependency {
                    object_id: p.revision.entity_id,
                    revision: Some(p.revision.clone()),
                    sources: procedure_references(p)
                        .iter()
                        .map(|e| e.source.clone())
                        .collect(),
                    canonical_groups: vec![],
                },
            );
        }
        self.check(c)?;
        Ok(out.into_values().collect())
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check(c)?;
        if !matches!(c.action, LifecycleAction::Export) || !(1..=128).contains(&limit) {
            return Err(error(c));
        }
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let objects = self.objects(c)?;
        let hash = digest(&objects).map_err(|_| error(c))?;
        let offset = match after {
            None => 0,
            Some(cursor) => {
                if cursor.len() > 128 {
                    return Err(error(c));
                }
                let (h, n) = cursor.split_once(':').ok_or_else(|| error(c))?;
                let index = n.parse::<usize>().map_err(|_| error(c))?;
                if h != hash || index == 0 || index >= objects.len() || n != index.to_string() {
                    return Err(error(c));
                }
                index
            }
        };
        let end = (offset + limit as usize).min(objects.len());
        if digest(&self.objects(c)?).map_err(|_| error(c))? != hash {
            return Err(error(c));
        }
        self.check(c)?;
        Ok(PortablePage {
            objects: objects[offset..end].to_vec(),
            next: (end < objects.len()).then(|| format!("{hash}:{end}")),
        })
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check(c)?;
        if !matches!(
            c.action,
            LifecycleAction::Delete | LifecycleAction::Exclude | LifecycleAction::Reindex
        ) {
            return Err(error(c));
        }
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let hash = digest(c).map_err(|_| error(c))?;
        let prior = self
            .examples
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT input_hash FROM prc_lifecycle_operations WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| error(c))?;
        if let Some(old) = prior.first() {
            if old != &hash {
                return Err(error(c));
            }
            self.check(c)?;
            return Ok(receipt(c));
        }
        let memory_seq = self.examples.writer.memory_seq().map_err(|_| error(c))?;
        let rows = self.rows().map_err(|_| error(c))?;
        let affected = self.affected(c, &rows)?;
        self.examples
            .temporary
            .lock()
            .map_err(|_| error(c))?
            .clear();
        self.examples
            .temporary_candidates
            .lock()
            .map_err(|_| error(c))?
            .clear();
        self.methods
            .clear_lifecycle_temporary()
            .map_err(|_| error(c))?;
        let spec = CommandSpec {
            idempotency_key: format!("prc:lifecycle:{}", c.operation_id),
            input_hash: hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.examples
            .writer
            .command_at_memory_seq(
                &spec,
                memory_seq,
                || {
                    if (self.gate)(c) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("procedure_lifecycle_revoked".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO prc_lifecycle_operations VALUES(?1,?2)",
                        [c.operation_id.to_string(), hash],
                    )?;
                    if !matches!(c.action, LifecycleAction::Reindex) {
                        for source in &c.targets {
                            tx.execute(
                                "INSERT OR IGNORE INTO prc_source_denials VALUES(?1)",
                                [source.idempotency_key()],
                            )?;
                        }
                    }
                    affected.delete_objects(tx)?;
                    for (id, revision) in &affected.retained_heads {
                        let key = id.to_string();
                        let revision = *revision as i64;
                        let head = tx.query_row(
                            "SELECT number FROM prc_method_heads WHERE method_id=?1",
                            [&key],
                            |row| row.get::<_, i64>(0),
                        )?;
                        if head != revision {
                            return Err(StorageError::Conflict);
                        }
                        tx.execute(
                            "DELETE FROM prc_method_revisions WHERE method_id=?1 AND number<?2",
                            rusqlite::params![key, revision],
                        )?;
                    }
                    tx.emit(
                        "procedure.lifecycle.withdrawn",
                        json!({
                            "operation_id": c.operation_id,
                            "objects": affected.retired().len() + affected.retained_heads.len(),
                            "retained_heads": affected.retained_heads.len(),
                            "execution_dispatched": false
                        }),
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(|_| error(c))?;
        self.check(c)?;
        Ok(receipt(c))
    }
}
fn receipt(c: &LifecycleCommand) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "PRC".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining: 0,
        complete: true,
    }
}
