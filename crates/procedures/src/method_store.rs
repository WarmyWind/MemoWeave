//! Versioned human-controlled method knowledge. Model candidates never update
//! an existing confirmed method. Every mutating action has an idempotency key.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodRecord {
    pub procedure: Procedure,
    pub candidate: EntityId,
    // A complete replacement backed by a separate user correction has its
    // own sources. Older versions still carry their extraction dependency.
    #[serde(default)]
    pub independently_authored: bool,
    pub operation: JobId,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodChangeReceipt {
    pub operation: JobId,
    pub revision: RevisionRef,
    pub state: ProcedureState,
}
/// A confirmed definition and the exact evidence it depends on.
pub struct ConfirmedMethod {
    pub procedure: Procedure,
    pub references: Vec<EvidenceRef>,
}
pub struct MethodSearch {
    pub methods: Vec<ConfirmedMethod>,
    pub incomplete: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct MethodExplanation {
    pub operation: JobId,
    pub method: EntityId,
    pub expected: Option<RevisionRef>,
    pub definition: ProcedureDraft,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MethodChangeAction {
    Confirm {
        proof: EvidenceRef,
    },
    Edit {
        draft: Box<ProcedureDraft>,
        proof: EvidenceRef,
    },
    ReplaceFromIndependentEvidence {
        draft: Box<ProcedureDraft>,
        proof: EvidenceRef,
    },
    Disable {
        proof: EvidenceRef,
    },
    RequireRevalidation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodChange {
    pub operation: JobId,
    pub expected: RevisionRef,
    pub use_scope: UseScope,
    pub epochs: Epochs,
    pub action: MethodChangeAction,
}
pub type MethodGate = Arc<dyn Fn(EntityId, &UseScope, &Epochs) -> bool + Send + Sync>;
#[derive(Default)]
struct TemporaryMethods {
    runs: BTreeMap<RunId, BTreeMap<EntityId, MethodRecord>>,
    operations: BTreeMap<RunId, BTreeMap<JobId, (String, MethodRecord)>>,
    closed: BTreeSet<RunId>,
}
pub fn method_migration() -> Migration {
    Migration {
        owner: "PRC",
        version: 3,
        tables: &["prc_method_heads", "prc_method_revisions"],
        sql: "CREATE TABLE prc_method_heads(method_id TEXT PRIMARY KEY,number INTEGER NOT NULL,scope_json TEXT NOT NULL); CREATE TABLE prc_method_revisions(method_id TEXT NOT NULL,number INTEGER NOT NULL,operation TEXT NOT NULL UNIQUE,input_hash TEXT NOT NULL,body_json TEXT NOT NULL,PRIMARY KEY(method_id,number));",
    }
}
fn encode(value: &impl Serialize) -> Result<String, ProcedureError> {
    serde_json::to_string(value).map_err(|_| ProcedureError::Invalid)
}
fn hash(value: &impl Serialize) -> Result<String, ProcedureError> {
    Ok(format!("{:x}", Sha256::digest(encode(value)?)))
}
pub struct MethodRepository {
    writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) examples: Arc<ExampleRepository>,
    pub(crate) resolver: Arc<dyn EvidenceResolver>,
    gate: MethodGate,
    clock: Arc<dyn Fn() -> TimeMark + Send + Sync>,
    temporary: Mutex<TemporaryMethods>,
    read_only: bool,
}
impl MethodRepository {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        examples: Arc<ExampleRepository>,
        resolver: Arc<dyn EvidenceResolver>,
        gate: MethodGate,
        clock: Arc<dyn Fn() -> TimeMark + Send + Sync>,
    ) -> Self {
        Self {
            writer,
            reader,
            examples,
            resolver,
            gate,
            clock,
            temporary: Mutex::default(),
            read_only: false,
        }
    }
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    pub(crate) fn raw(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<MethodRecord, ProcedureError> {
        if let UseScope::RunOnly { run_id } = scope {
            return self
                .temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .runs
                .get(run_id)
                .and_then(|r| r.get(&id))
                .cloned()
                .ok_or(ProcedureError::Unavailable);
        }
        let scope_json = encode(scope)?;
        let rows=self.reader.query(|c|c.query_map("SELECT v.body_json FROM prc_method_heads h JOIN prc_method_revisions v ON h.method_id=v.method_id AND h.number=v.number WHERE h.method_id=?1 AND h.scope_json=?2",[id.to_string(),scope_json],|r|r.get::<_,String>(0))).map_err(|_|ProcedureError::Persistence)?;
        serde_json::from_str(rows.first().ok_or(ProcedureError::Unavailable)?)
            .map_err(|_| ProcedureError::Persistence)
    }
    pub(crate) fn allowed(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<(), ProcedureError> {
        if epochs.validate().is_ok()
            && crate::lifecycle::object_allowed(&self.reader, id)
            && (self.gate)(id, scope, epochs)
        {
            Ok(())
        } else {
            Err(ProcedureError::Unavailable)
        }
    }
    pub fn get(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<MethodRecord, ProcedureError> {
        self.allowed(id, scope, epochs)?;
        let review_required =
            *scope == UseScope::LongTerm && crate::recovery::review_required(&self.reader, id)?;
        let mut record = self.raw(id, scope)?;
        if !crate::lifecycle::references_allowed(
            &self.reader,
            &crate::lifecycle::procedure_references(&record.procedure),
        ) {
            return Err(ProcedureError::Unavailable);
        }
        record.procedure.validate(&*self.resolver)?;
        if review_required {
            if !record.independently_authored {
                self.examples.candidate(record.candidate, scope, epochs)?;
            }
            review_projection(&mut record);
        }
        self.allowed(id, scope, epochs)?;
        Ok(record)
    }

    /// A metadata recheck for consumers that already hold the exact validated
    /// evidence set and independently check whether it is still readable.
    pub fn current_confirmed_revision(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<RevisionRef, ProcedureError> {
        self.allowed(id, scope, epochs)?;
        if *scope == UseScope::LongTerm && crate::recovery::review_required(&self.reader, id)? {
            return Err(ProcedureError::Unavailable);
        }
        let record = self.raw(id, scope)?;
        if record.procedure.state != ProcedureState::Confirmed
            || !crate::lifecycle::references_allowed(
                &self.reader,
                &crate::lifecycle::procedure_references(&record.procedure),
            )
        {
            return Err(ProcedureError::Unavailable);
        }
        self.allowed(id, scope, epochs)?;
        Ok(record.procedure.revision)
    }

    pub fn confirmed(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<ConfirmedMethod, ProcedureError> {
        let record = self.get(id, scope, epochs)?;
        if record.procedure.state != ProcedureState::Confirmed {
            return Err(ProcedureError::Unavailable);
        }
        let mut references = crate::lifecycle::procedure_references(&record.procedure)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        if !record.independently_authored {
            let extraction = self.examples.candidate(record.candidate, scope, epochs)?;
            for dependency in &extraction.dependencies {
                let example = self.examples.get(dependency.example, scope, epochs)?;
                if example.fingerprint != dependency.fingerprint {
                    return Err(ProcedureError::Stale);
                }
                references.extend(
                    crate::lifecycle::example_references(&example.input)
                        .into_iter()
                        .cloned(),
                );
            }
        }
        let mut seen = BTreeSet::new();
        references.retain(|reference| encode(reference).is_ok_and(|key| seen.insert(key)));
        if references.is_empty() || references.len() > 128 {
            return Err(ProcedureError::Unavailable);
        }
        if self.raw(id, scope)?.procedure.revision != record.procedure.revision {
            return Err(ProcedureError::Stale);
        }
        self.allowed(id, scope, epochs)?;
        Ok(ConfirmedMethod {
            procedure: record.procedure,
            references,
        })
    }

    /// Discover current long-term procedures for a project or the general
    /// library. The consumer must still check its own disclosure boundary.
    pub fn confirmed_in_project(
        &self,
        project: Option<EntityId>,
        epochs: &Epochs,
    ) -> Result<MethodSearch, ProcedureError> {
        const SCAN_LIMIT: usize = 64;
        epochs.validate().map_err(|_| ProcedureError::Unavailable)?;
        let scope = UseScope::LongTerm;
        let stored_scope = encode(&scope)?;
        let ids = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT h.method_id FROM prc_method_heads h
                 JOIN prc_method_revisions v ON h.method_id=v.method_id AND h.number=v.number
                 WHERE h.scope_json=?1 AND json_extract(v.body_json,'$.procedure.state')='confirmed'
                   AND (json_extract(v.body_json,'$.procedure.draft.scope.project') IS NULL
                        OR json_extract(v.body_json,'$.procedure.draft.scope.project')=?2)
                 ORDER BY json_extract(v.body_json,'$.procedure.draft.scope.project') IS NULL,
                          h.method_id LIMIT ?3",
                    rusqlite::params![
                        stored_scope,
                        project.map(|p| p.to_string()),
                        (SCAN_LIMIT + 1) as i64
                    ],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(|_| ProcedureError::Persistence)?;
        let incomplete = ids.len() > SCAN_LIMIT;
        let mut methods = Vec::new();
        for key in ids.into_iter().take(SCAN_LIMIT) {
            let id = serde_json::from_value(serde_json::Value::String(key))
                .map_err(|_| ProcedureError::Persistence)?;
            let method = match self.confirmed(id, &scope, epochs) {
                Ok(method) => method,
                Err(
                    ProcedureError::Unavailable
                    | ProcedureError::Stale
                    | ProcedureError::ConfirmationRequired,
                ) => continue,
                Err(error) => return Err(error),
            };
            let bound = method.procedure.draft.scope.project;
            if bound.is_none() || bound == project {
                methods.push(method);
            }
        }
        Ok(MethodSearch {
            methods,
            incomplete,
        })
    }
    /// The local library reads reviewable and disabled heads as well as confirmed ones.
    pub fn library(
        &self,
        after: Option<EntityId>,
        epochs: &Epochs,
    ) -> Result<(Vec<MethodRecord>, Option<EntityId>), ProcedureError> {
        const PAGE: usize = 32;
        epochs.validate().map_err(|_| ProcedureError::Unavailable)?;
        let scope = UseScope::LongTerm;
        let scope_json = encode(&scope)?;
        let after = after.map_or_else(String::new, |id| id.to_string());
        let rows = self.reader.query(|db| db.query_map(
            "SELECT method_id FROM prc_method_heads WHERE scope_json=?1 AND method_id>?2 ORDER BY method_id LIMIT ?3",
            rusqlite::params![scope_json, after, (PAGE + 1) as i64], |row| row.get::<_, String>(0),
        )).map_err(|_| ProcedureError::Persistence)?;
        let mut entries = Vec::new();
        let mut last = None;
        for row in rows.iter().take(PAGE) {
            let id = serde_json::from_value(serde_json::Value::String(row.clone()))
                .map_err(|_| ProcedureError::Persistence)?;
            last = Some(id);
            match self.get(id, &scope, epochs) {
                Ok(record) => entries.push(record),
                Err(
                    ProcedureError::Unavailable
                    | ProcedureError::Stale
                    | ProcedureError::ConfirmationRequired,
                ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok((entries, if rows.len() > PAGE { last } else { None }))
    }
    fn replay(
        &self,
        operation: JobId,
        input_hash: &str,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<Option<MethodRecord>, ProcedureError> {
        self.allowed(id, scope, epochs)?;
        let row = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .operations
                .get(run_id)
                .and_then(|r| r.get(&operation))
                .cloned()
        } else {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT input_hash,body_json FROM prc_method_revisions WHERE operation=?1",
                        [operation.to_string()],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )
                })
                .map_err(|_| ProcedureError::Persistence)?;
            rows.first()
                .map(|(hash, json)| {
                    serde_json::from_str(json)
                        .map(|record| (hash.clone(), record))
                        .map_err(|_| ProcedureError::Persistence)
                })
                .transpose()?
        };
        if let Some((old, record)) = row {
            if old != input_hash
                || record.procedure.revision.entity_id != id
                || record.procedure.draft.use_scope != *scope
            {
                return Err(ProcedureError::Stale);
            }
            return Ok(Some(record));
        }
        Ok(None)
    }
    pub fn adopt_candidate(
        &self,
        operation: JobId,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<MethodRecord, ProcedureError> {
        self.adopt_candidate_guarded(operation, id, scope, epochs, &|| true)
    }
    pub fn adopt_candidate_guarded(
        &self,
        operation: JobId,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<MethodRecord, ProcedureError> {
        if self.read_only || !live() {
            return Err(ProcedureError::Stale);
        }
        self.allowed(id, scope, epochs)?;
        let input_hash = hash(&("adopt_method_candidate", id, scope))?;
        if let Some(record) = self.replay(operation, &input_hash, id, scope, epochs)? {
            return self.get(record.procedure.revision.entity_id, scope, epochs);
        }
        if self.raw(id, scope).is_ok() {
            return Err(ProcedureError::Stale);
        }
        let candidate = self.examples.candidate(id, scope, epochs)?;
        let record = MethodRecord {
            procedure: candidate.result.candidate,
            candidate: id,
            independently_authored: false,
            operation,
            epochs: epochs.clone(),
        };
        self.write(record, None, input_hash, false, live)
    }
    pub fn explanation_text(explanation: &MethodExplanation) -> Result<String, ProcedureError> {
        let definition = &explanation.definition;
        if definition.use_scope != UseScope::LongTerm
            || explanation
                .expected
                .as_ref()
                .is_some_and(|r| r.entity_id != explanation.method)
        {
            return Err(ProcedureError::Invalid);
        }
        definition.validate_explanation()?;
        encode(&serde_json::json!({
            "action": "explain_method_knowledge",
            "explanation": explanation,
        }))
    }

    pub fn explain(
        &self,
        explanation: MethodExplanation,
        proof: EvidenceRef,
        epochs: &Epochs,
    ) -> Result<MethodRecord, ProcedureError> {
        if self.read_only {
            return Err(ProcedureError::Unavailable);
        }
        let scope = UseScope::LongTerm;
        self.allowed(explanation.method, &scope, epochs)?;
        let text = Self::explanation_text(&explanation)?;
        let input_hash = hash(&(&text, &proof))?;
        if self
            .replay(
                explanation.operation,
                &input_hash,
                explanation.method,
                &scope,
                epochs,
            )?
            .is_some()
        {
            return self.get(explanation.method, &scope, epochs);
        }
        self.proof(&proof, &scope, &text)?;
        let mut draft = explanation.definition;
        draft.attach_explanation(&proof);
        let at = (self.clock)();
        let procedure = if let Some(expected) = &explanation.expected {
            let mut current = self.raw(explanation.method, &scope)?.procedure;
            current.require_revalidation(expected, at)?;
            current.draft = draft;
            current
        } else {
            let mut candidate = Procedure::candidate(draft, at)?;
            candidate.revision.entity_id = explanation.method;
            candidate.state = ProcedureState::AwaitingReview;
            candidate
        };
        let record = MethodRecord {
            procedure,
            candidate: explanation.method,
            independently_authored: true,
            operation: explanation.operation,
            epochs: epochs.clone(),
        };
        self.write(record, explanation.expected, input_hash, false, &|| true)
    }

    pub fn change_confirmation_text(change: &MethodChange) -> Result<String, ProcedureError> {
        let action = match &change.action {
            MethodChangeAction::Edit { draft, .. } => {
                serde_json::json!({"kind":"edit_method_knowledge","definition":draft})
            }
            MethodChangeAction::ReplaceFromIndependentEvidence { draft, .. } => {
                serde_json::json!({"kind":"replace_method_from_independent_evidence","definition":draft})
            }
            MethodChangeAction::Disable { .. } => {
                serde_json::json!({"kind":"disable_method_knowledge"})
            }
            _ => return Err(ProcedureError::Invalid),
        };
        Ok(serde_json::json!({"action":action,"expected_revision":change.expected,"use_scope":change.use_scope,"operation":change.operation}).to_string())
    }
    fn proof(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
        text: &str,
    ) -> Result<(), ProcedureError> {
        let resolved = self
            .resolver
            .resolve(reference, scope)
            .map_err(|_| ProcedureError::Unavailable)?;
        if resolved.source_kind != SourceKind::UserCorrection
            || resolved.current_revision != reference.source_revision
            || resolved.exact_text.as_deref() != Some(text)
        {
            return Err(ProcedureError::ConfirmationRequired);
        }
        Ok(())
    }
    pub fn change(&self, change: MethodChange) -> Result<MethodChangeReceipt, ProcedureError> {
        if self.read_only {
            return Err(ProcedureError::Unavailable);
        }
        let id = change.expected.entity_id;
        self.allowed(id, &change.use_scope, &change.epochs)?;
        let input_hash = hash(&change)?;
        if self
            .replay(
                change.operation,
                &input_hash,
                id,
                &change.use_scope,
                &change.epochs,
            )?
            .is_some()
        {
            let review_required = change.use_scope == UseScope::LongTerm
                && crate::recovery::review_required(&self.reader, id)?;
            let mut current = self.raw(id, &change.use_scope)?;
            if review_required {
                review_projection(&mut current);
            }
            self.allowed(id, &change.use_scope, &change.epochs)?;
            return Ok(MethodChangeReceipt {
                operation: change.operation,
                revision: current.procedure.revision,
                state: current.procedure.state,
            });
        }
        let mut current = self.raw(id, &change.use_scope)?;
        if current.procedure.revision != change.expected {
            return Err(ProcedureError::Stale);
        }
        let at = (self.clock)();
        let restrictive = matches!(
            change.action,
            MethodChangeAction::Disable { .. } | MethodChangeAction::RequireRevalidation
        );
        match &change.action {
            MethodChangeAction::Confirm { proof } => {
                if change.use_scope == UseScope::LongTerm
                    && crate::recovery::review_required(&self.reader, id)?
                {
                    review_projection(&mut current);
                }
                current
                    .procedure
                    .confirm(&change.expected, proof.clone(), &*self.resolver, at)?
            }
            MethodChangeAction::Edit { draft, proof }
            | MethodChangeAction::ReplaceFromIndependentEvidence { draft, proof } => {
                if draft.use_scope != change.use_scope {
                    return Err(ProcedureError::Invalid);
                }
                self.proof(
                    proof,
                    &change.use_scope,
                    &Self::change_confirmation_text(&change)?,
                )?;
                draft.validate_sources(&*self.resolver)?;
                current
                    .procedure
                    .require_revalidation(&change.expected, at)?;
                current.procedure.draft = (**draft).clone();
                for step in &mut current.procedure.draft.steps {
                    if !step.evidence.contains(proof) {
                        step.evidence.push(proof.clone());
                    }
                }
                current.procedure.draft.validate_sources(&*self.resolver)?;
                if matches!(
                    change.action,
                    MethodChangeAction::ReplaceFromIndependentEvidence { .. }
                ) {
                    current.independently_authored = true;
                }
            }
            MethodChangeAction::Disable { proof } => {
                self.proof(
                    proof,
                    &change.use_scope,
                    &Self::change_confirmation_text(&change)?,
                )?;
                current.procedure.disable(&change.expected, at)?
            }
            MethodChangeAction::RequireRevalidation => current
                .procedure
                .require_revalidation(&change.expected, at)?,
        }
        current.operation = change.operation;
        current.epochs = change.epochs.clone();
        let saved = self.write(
            current,
            Some(change.expected),
            input_hash,
            restrictive,
            &|| true,
        )?;
        Ok(MethodChangeReceipt {
            operation: change.operation,
            revision: saved.procedure.revision,
            state: saved.procedure.state,
        })
    }
    fn write(
        &self,
        record: MethodRecord,
        expected: Option<RevisionRef>,
        input_hash: String,
        restrictive: bool,
        live: &dyn Fn() -> bool,
    ) -> Result<MethodRecord, ProcedureError> {
        let id = record.procedure.revision.entity_id;
        let scope = record.procedure.draft.use_scope.clone();
        let validate = || -> Result<(), ProcedureError> {
            self.allowed(id, &scope, &record.epochs)?;
            if record.procedure.revision.number != expected.as_ref().map_or(1, |r| r.number + 1) {
                return Err(ProcedureError::Invalid);
            }
            if !restrictive {
                if !crate::lifecycle::references_allowed(
                    &self.reader,
                    &crate::lifecycle::procedure_references(&record.procedure),
                ) {
                    return Err(ProcedureError::Unavailable);
                }
                record.procedure.validate(&*self.resolver)?;
                if record.procedure.state == ProcedureState::Confirmed
                    && !record.independently_authored
                {
                    self.examples
                        .candidate(record.candidate, &scope, &record.epochs)?;
                }
            }
            if let Some(expected) = &expected
                && self.raw(id, &scope)?.procedure.revision != *expected
            {
                return Err(ProcedureError::Stale);
            }
            if !live() {
                return Err(ProcedureError::Stale);
            }
            Ok(())
        };
        validate()?;
        if let UseScope::RunOnly { run_id } = scope {
            let mut state = self
                .temporary
                .lock()
                .map_err(|_| ProcedureError::Persistence)?;
            if state.closed.contains(&run_id)
                || (!state.runs.contains_key(&run_id)
                    && state.runs.len() + state.closed.len() >= 64)
                || state
                    .operations
                    .get(&run_id)
                    .is_some_and(|ops| ops.len() >= 1024)
            {
                return Err(ProcedureError::Unavailable);
            }
            let run = state.runs.entry(run_id).or_default();
            if run.len() >= 128 && !run.contains_key(&id) {
                return Err(ProcedureError::Unavailable);
            }
            if expected.as_ref() != run.get(&id).map(|r| &r.procedure.revision) {
                return Err(ProcedureError::Stale);
            }
            self.allowed(id, &scope, &record.epochs)?;
            run.insert(id, record.clone());
            state
                .operations
                .entry(run_id)
                .or_default()
                .insert(record.operation, (input_hash, record.clone()));
            drop(state);
            self.allowed(id, &scope, &record.epochs)?;
            return Ok(record);
        }
        let body = Zeroizing::new(encode(&record)?);
        let scope_json = encode(&scope)?;
        let clear_review = record.procedure.state == ProcedureState::Confirmed
            && crate::recovery::review_required(&self.reader, id)?;
        self.writer.command(&CommandSpec {idempotency_key:format!("prc:method:{}",record.operation),input_hash:input_hash.clone(),epochs:record.epochs.clone(),compare_and_swap:vec![CompareAndSwap {entity_key:format!("method:{id}"),expected_revision:expected.as_ref().map_or(0,|r|r.number)}]},||validate().map_err(|_|StorageError::Rejected("method_knowledge_changed".into())),|tx|{
            tx.execute("INSERT INTO prc_method_revisions VALUES(?1,?2,?3,?4,?5)",rusqlite::params![id.to_string(),record.procedure.revision.number as i64,record.operation.to_string(),input_hash,&*body])?;
            tx.execute("INSERT INTO prc_method_heads VALUES(?1,?2,?3) ON CONFLICT(method_id) DO UPDATE SET number=excluded.number",rusqlite::params![id.to_string(),record.procedure.revision.number as i64,scope_json])?;
            if clear_review {
                tx.execute("DELETE FROM prc_method_review_required WHERE method_id=?1", [id.to_string()])?;
            }
            tx.emit("procedure.revised",serde_json::json!({"method":id,"revision":record.procedure.revision}))?;Ok(serde_json::json!({"method":id}))
        }).map_err(|_|ProcedureError::Stale)?;
        self.allowed(id, &scope, &record.epochs)?;
        if !restrictive {
            if !crate::lifecycle::references_allowed(
                &self.reader,
                &crate::lifecycle::procedure_references(&record.procedure),
            ) {
                return Err(ProcedureError::Unavailable);
            }
            record.procedure.validate(&*self.resolver)?;
        }
        Ok(record)
    }
    pub fn end_run(&self, run: RunId) -> Result<usize, ProcedureError> {
        let mut state = self
            .temporary
            .lock()
            .map_err(|_| ProcedureError::Persistence)?;
        if !state.runs.contains_key(&run)
            && !state.closed.contains(&run)
            && state.runs.len() + state.closed.len() >= 64
        {
            return Err(ProcedureError::Unavailable);
        }
        let count = state.runs.remove(&run).map_or(0, |r| r.len());
        state.operations.remove(&run);
        state.closed.insert(run);
        Ok(count)
    }
    pub(crate) fn clear_lifecycle_temporary(&self) -> Result<(), ProcedureError> {
        let mut state = self
            .temporary
            .lock()
            .map_err(|_| ProcedureError::Persistence)?;
        let ids = state.runs.keys().copied().collect::<Vec<_>>();
        state.runs.clear();
        state.operations.clear();
        state.closed.extend(ids);
        Ok(())
    }
}

fn review_projection(record: &mut MethodRecord) {
    if record.procedure.state == ProcedureState::Confirmed {
        record.procedure.state = ProcedureState::NeedsRevalidation;
        record.procedure.confirmation = None;
    }
}
