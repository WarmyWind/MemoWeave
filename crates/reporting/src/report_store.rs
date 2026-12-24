//! Module-owned encrypted persistence. R1 snapshots never enter the writer.
use crate::{editing::StoredReport, *};
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, RwLock},
};
use zeroize::Zeroizing;
pub type ReportAccessGate = Arc<dyn Fn(EntityId, &UseScope, &Epochs) -> bool + Send + Sync>;
pub type ReportLifecycleGate =
    Arc<dyn Fn(&memoweave_domain::ports::LifecycleCommand) -> bool + Send + Sync>;
pub struct ReportWriteContext {
    pub operation: JobId,
    pub id: EntityId,
    pub use_scope: UseScope,
    pub epochs: Epochs,
    pub expected_generation: u64,
}
pub struct ReportListItem {
    pub id: EntityId,
    pub title: String,
    pub period: Option<TimeRange>,
    pub project: Option<EntityId>,
    pub body_revision: u64,
    pub check_state: ReportCheckState,
}
pub struct ReportListPage {
    pub reports: Vec<ReportListItem>,
    pub next: Option<EntityId>,
}
pub fn report_migration() -> Migration {
    Migration {
        owner: "RPT",
        version: 1,
        tables: &["rpt_documents", "rpt_operations"],
        sql: "CREATE TABLE rpt_documents(report_id TEXT PRIMARY KEY,generation INTEGER NOT NULL,scope_json TEXT NOT NULL,body_json TEXT NOT NULL); CREATE TABLE rpt_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,report_id TEXT NOT NULL);",
    }
}
#[derive(Default)]
pub(crate) struct TemporaryReports {
    pub documents: BTreeMap<(RunId, EntityId), StoredReport>,
    pub operations: BTreeMap<(RunId, JobId), (String, EntityId)>,
    pub closed: BTreeSet<RunId>,
    pub sizes: BTreeMap<(RunId, EntityId), usize>,
    pub total_bytes: usize,
}
pub struct ReportRepository {
    pub(crate) writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) resolver: Arc<dyn EvidenceResolver>,
    pub(crate) gate: ReportAccessGate,
    pub(crate) temporary: Mutex<TemporaryReports>,
    pub(crate) serial: Mutex<()>,
    pub(crate) denied: RwLock<BTreeSet<String>>,
    pub(crate) lifecycle_gate: Option<ReportLifecycleGate>,
    pub(crate) recovery: Option<Arc<crate::recovery::ReportRecoveryControl>>,
    pub(crate) published_recovery: bool,
    write_gate: Option<ReportAccessGate>,
}
fn encoded(value: &impl Serialize) -> Result<String, ReportingError> {
    serde_json::to_string(value).map_err(|_| ReportingError::Invalid)
}
pub(crate) fn report_input_hash(value: &impl Serialize) -> Result<String, ReportingError> {
    Ok(crate::editing::hash(encoded(value)?.as_bytes()))
}
impl ReportRepository {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        resolver: Arc<dyn EvidenceResolver>,
        gate: ReportAccessGate,
    ) -> Result<Self, ReportingError> {
        let denied = reader
            .query(|c| c.query_map("SELECT key FROM rpt_denials", [], |r| r.get::<_, String>(0)))
            .map_err(|_| ReportingError::Incomplete)?
            .into_iter()
            .collect();
        Ok(Self {
            writer,
            reader,
            resolver,
            gate,
            temporary: Mutex::default(),
            serial: Mutex::new(()),
            denied: RwLock::new(denied),
            lifecycle_gate: None,
            recovery: None,
            published_recovery: false,
            write_gate: None,
        })
    }
    pub fn with_lifecycle_authority(mut self, gate: ReportLifecycleGate) -> Self {
        self.lifecycle_gate = Some(gate);
        self
    }
    pub fn with_write_authority(mut self, gate: ReportAccessGate) -> Self {
        self.write_gate = Some(gate);
        self
    }
    pub(crate) fn allowed(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<(), ReportingError> {
        if epochs.validate().is_err() || !(self.gate)(id, scope, epochs) {
            return Err(ReportingError::Incomplete);
        }
        Ok(())
    }
    pub(crate) fn raw(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<ReportEditor, ReportingError> {
        let stored = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| ReportingError::Incomplete)?
                .documents
                .get(&(*run_id, id))
                .cloned()
                .ok_or(ReportingError::Incomplete)?
        } else {
            let scope_json = encoded(scope)?;
            let row = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT body_json FROM rpt_documents WHERE report_id=?1 AND scope_json=?2",
                        [id.to_string(), scope_json],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| ReportingError::Incomplete)?;
            serde_json::from_str(&row).map_err(|_| ReportingError::Incomplete)?
        };
        if stored.id != id
            || stored.use_scope != *scope
            || stored.generation == 0
            || stored.generation > MAX_WIRE_INTEGER
            || stored.bodies.get(&stored.current.number).is_none_or(|b| {
                b.revision != stored.current
                    || stored
                        .bases
                        .get(&b.basis.number)
                        .is_none_or(|basis| basis.revision != b.basis)
            })
            || stored
                .bases
                .get(&stored.available_basis.number)
                .is_none_or(|b| b.revision != stored.available_basis)
        {
            return Err(ReportingError::Incomplete);
        }
        Ok(ReportEditor { stored })
    }
    pub(crate) fn validate_sources(&self, report: &ReportEditor) -> Result<(), ReportingError> {
        self.validate_evidence(&report.stored.use_scope, &report.all_dependencies())
    }

    pub(crate) fn validate_evidence(
        &self,
        scope: &UseScope,
        evidence: &[&EvidenceRef],
    ) -> Result<(), ReportingError> {
        let denied = self.denied.read().map_err(|_| ReportingError::Incomplete)?;
        if evidence.iter().any(|e| {
            denied.contains(&format!("s:{}", e.source.idempotency_key()))
                || denied.contains(&format!("r:{}", e.source_revision.revision_id))
        }) {
            return Err(ReportingError::Incomplete);
        }
        drop(denied);
        for reference in evidence {
            let resolved = self
                .resolver
                .resolve(reference, scope)
                .map_err(|_| ReportingError::Incomplete)?;
            if resolved.current_revision != reference.source_revision {
                return Err(ReportingError::Incomplete);
            }
        }
        Ok(())
    }
    pub fn load(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<ReportEditor, ReportingError> {
        self.allowed(id, scope, epochs)?;
        let mut report = self.raw(id, scope)?;
        if let Some(control) = self.recovery.as_ref().filter(|control| {
            !self.published_recovery || control.includes_report(id)
        }) {
            self.project_recovered(&mut report, control)?;
        } else {
            self.validate_sources(&report)?;
        }
        self.allowed(id, scope, epochs)?;
        Ok(report)
    }
    /// A cursor follows report IDs. Each visible row uses the same current
    /// scope and evidence checks as opening a report directly.
    pub fn long_term_page(
        &self,
        epochs: &Epochs,
        after: Option<EntityId>,
        size: u32,
    ) -> Result<ReportListPage, ReportingError> {
        if !(1..=32).contains(&size) || epochs.validate().is_err() {
            return Err(ReportingError::Invalid);
        }
        let scope = UseScope::LongTerm;
        let scope_json = encoded(&scope)?;
        let after = after.map(|id| id.to_string()).unwrap_or_default();
        let ids = self.reader.query(|c| {
            c.query_map(
                "SELECT report_id FROM rpt_documents WHERE scope_json=?1 AND report_id>?2 ORDER BY report_id LIMIT ?3",
                (&scope_json, &after, size + 1),
                |r| r.get::<_, String>(0),
            )
        }).map_err(|_| ReportingError::Incomplete)?;
        let mut next = None;
        let mut reports = Vec::new();
        for id in ids.iter().take(size as usize) {
            let id = serde_json::from_value(serde_json::Value::String(id.clone()))
                .map_err(|_| ReportingError::Incomplete)?;
            next = Some(id);
            if let Ok(report) = self.load(id, &scope, epochs) {
                let body = report.current();
                let coverage = report.body_basis().coverage.as_ref();
                reports.push(ReportListItem {
                    id,
                    title: body.ast.title.clone(),
                    period: coverage.map(|c| c.period.clone()),
                    project: coverage.and_then(|c| c.project),
                    body_revision: body.revision.number,
                    check_state: body.check_state.clone(),
                });
            }
        }
        Ok(ReportListPage {
            reports,
            next: next.filter(|_| ids.len() > size as usize),
        })
    }
    fn replay(
        &self,
        operation: JobId,
        input: &str,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<bool, ReportingError> {
        let old = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| ReportingError::Incomplete)?
                .operations
                .get(&(*run_id, operation))
                .cloned()
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT input_hash,report_id FROM rpt_operations WHERE operation_id=?1",
                        [operation.to_string()],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )
                })
                .map_err(|_| ReportingError::Incomplete)?
                .first()
                .map(|(hash, id)| {
                    serde_json::from_value(serde_json::Value::String(id.clone()))
                        .map(|id| (hash.clone(), id))
                        .map_err(|_| ReportingError::Invalid)
                })
                .transpose()?
        };
        if let Some((hash, old_id)) = old {
            if hash != input || old_id != id {
                return Err(ReportingError::Invalid);
            }
            return Ok(true);
        }
        Ok(false)
    }
    pub fn create(
        &self,
        context: &ReportWriteContext,
        engine: &ReportEngine,
        sheet: &EvidenceSheet,
        plan: &ReportPlan,
        at: TimeMark,
    ) -> Result<ReportEditor, ReportingError> {
        let operation = context.operation;
        let id = context.id;
        if context.expected_generation != 0
            || context.use_scope != sheet.request.use_scope
            || context.epochs != sheet.request.epochs
        {
            return Err(ReportingError::Invalid);
        }
        let _lock = self.serial.lock().map_err(|_| ReportingError::Incomplete)?;
        let scope = &sheet.request.use_scope;
        let epochs = &sheet.request.epochs;
        self.allowed(id, scope, epochs)?;
        let hash = report_input_hash(&("create", id, sheet.sha256()?, plan))?;
        if self.replay(operation, &hash, id, scope)? {
            return self.load(id, scope, epochs);
        }
        let editor = ReportEditor::create(id, engine, sheet, plan, at)?;
        self.persist(operation, hash, 0, editor, epochs, false)
    }
    fn apply(
        &self,
        context: &ReportWriteContext,
        input: &impl Serialize,
        change: impl FnOnce(&mut ReportEditor) -> Result<(), ReportingError>,
    ) -> Result<ReportEditor, ReportingError> {
        let operation = context.operation;
        let id = context.id;
        let scope = &context.use_scope;
        let epochs = &context.epochs;
        let expected_generation = context.expected_generation;
        let _lock = self.serial.lock().map_err(|_| ReportingError::Incomplete)?;
        self.allowed(id, scope, epochs)?;
        let hash = report_input_hash(&(id, scope, expected_generation, input))?;
        if self.replay(operation, &hash, id, scope)? {
            return self.load(id, scope, epochs);
        }
        let mut report = self.load(id, scope, epochs)?;
        if report.stored.generation != expected_generation {
            return Err(ReportingError::Incomplete);
        }
        change(&mut report)?;
        self.persist(operation, hash, expected_generation, report, epochs, false)
    }
    pub fn edit(
        &self,
        context: &ReportWriteContext,
        ast: ReportAst,
        witness: EvidenceRef,
        at: TimeMark,
    ) -> Result<ReportEditor, ReportingError> {
        let input = serde_json::json!({"action":"edit","ast":ast,"witness":witness});
        self.apply(context, &input, |r| {
            r.edit(&r.stored.current.clone(), ast, witness, &*self.resolver, at)?;
            Ok(())
        })
    }
    pub fn offer_basis(
        &self,
        context: &ReportWriteContext,
        engine: &ReportEngine,
        sheet: &EvidenceSheet,
        plan: &ReportPlan,
        at: TimeMark,
    ) -> Result<ReportEditor, ReportingError> {
        if sheet.request.epochs != context.epochs {
            return Err(ReportingError::Incomplete);
        }
        self.apply(context, &("offer_basis", sheet.sha256()?, plan), |r| {
            r.offer_basis(engine, sheet, plan, at)?;
            Ok(())
        })
    }
    pub fn regenerate(
        &self,
        context: &ReportWriteContext,
        witness: EvidenceRef,
        at: TimeMark,
    ) -> Result<ReportEditor, ReportingError> {
        self.apply(context, &("regenerate", &witness), |r| {
            r.regenerate(
                &r.stored.current.clone(),
                witness.clone(),
                &*self.resolver,
                at,
            )?;
            Ok(())
        })
    }
    pub fn record_output(
        &self,
        context: &ReportWriteContext,
        readback: ReportOutputReadback,
    ) -> Result<ReportEditor, ReportingError> {
        let hash = report_input_hash(&(
            readback.disk.artifact,
            &readback.disk.body_revision,
            readback.disk.format,
            &readback.disk.sha256,
            readback.disk.bytes,
        ))?;
        self.apply(context, &("output", hash), |r| {
            r.accept_disk_readback(readback)
        })
    }
    pub(crate) fn persist(
        &self,
        operation: JobId,
        input_hash: String,
        expected: u64,
        report: ReportEditor,
        epochs: &Epochs,
        restrictive: bool,
    ) -> Result<ReportEditor, ReportingError> {
        self.persist_checked(
            operation,
            input_hash,
            expected,
            report,
            epochs,
            restrictive,
            &|| true,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn persist_checked(
        &self,
        operation: JobId,
        input_hash: String,
        expected: u64,
        mut report: ReportEditor,
        epochs: &Epochs,
        restrictive: bool,
        authority: &dyn Fn() -> bool,
    ) -> Result<ReportEditor, ReportingError> {
        let id = report.stored.id;
        let scope = report.stored.use_scope.clone();
        if expected >= MAX_WIRE_INTEGER
            || report.stored.bodies.len() > 256
            || report.stored.bases.len() > 256
        {
            return Err(ReportingError::Invalid);
        }
        report.stored.generation = expected + 1;
        let validate = || {
            if !authority() {
                return Err(ReportingError::Incomplete);
            }
            self.allowed(id, &scope, epochs)?;
            if !restrictive {
                if self
                    .write_gate
                    .as_ref()
                    .is_some_and(|gate| !gate(id, &scope, epochs))
                {
                    return Err(ReportingError::Incomplete);
                }
                self.validate_sources(&report)?;
            }
            Ok(())
        };
        validate()?;
        let body = Zeroizing::new(encoded(&report.stored)?);
        if body.len() > 16 * 1024 * 1024 {
            return Err(ReportingError::Invalid);
        }
        if let UseScope::RunOnly { run_id } = scope {
            let mut state = self
                .temporary
                .lock()
                .map_err(|_| ReportingError::Incomplete)?;
            let runs = state
                .documents
                .keys()
                .map(|(r, _)| *r)
                .collect::<BTreeSet<_>>();
            if state.closed.contains(&run_id)
                || (!runs.contains(&run_id) && runs.len() + state.closed.len() >= 64)
                || state.documents.keys().filter(|(r, _)| *r == run_id).count() >= 128
                    && !state.documents.contains_key(&(run_id, id))
                || state
                    .operations
                    .keys()
                    .filter(|(r, _)| *r == run_id)
                    .count()
                    >= 1024
            {
                return Err(ReportingError::Incomplete);
            }
            if state
                .documents
                .get(&(run_id, id))
                .map_or(0, |r| r.generation)
                != expected
            {
                return Err(ReportingError::Incomplete);
            }
            let total = state.total_bytes - state.sizes.get(&(run_id, id)).copied().unwrap_or(0)
                + body.len();
            if total > 64 * 1024 * 1024 {
                return Err(ReportingError::Incomplete);
            }
            validate()?;
            state.total_bytes = total;
            state.sizes.insert((run_id, id), body.len());
            state.documents.insert((run_id, id), report.stored.clone());
            state
                .operations
                .insert((run_id, operation), (input_hash, id));
            drop(state);
            validate()?;
            return Ok(report);
        }
        let scope_json = encoded(&scope)?;
        self.writer.command(&CommandSpec {idempotency_key:format!("rpt:{operation}"),input_hash:input_hash.clone(),epochs:epochs.clone(),compare_and_swap:vec![CompareAndSwap {entity_key:format!("report:{id}"),expected_revision:expected}]},||validate().map_err(|_|StorageError::Rejected("report_changed".into())),|tx|{
            tx.execute("INSERT INTO rpt_documents VALUES(?1,?2,?3,?4) ON CONFLICT(report_id) DO UPDATE SET generation=excluded.generation,body_json=excluded.body_json",rusqlite::params![id.to_string(),report.stored.generation as i64,scope_json,&*body])?;tx.execute("INSERT INTO rpt_operations VALUES(?1,?2,?3)",[operation.to_string(),input_hash,id.to_string()])?;tx.emit("report.revised",serde_json::json!({"report":id,"generation":report.stored.generation,"body":report.stored.current}))?;Ok(serde_json::json!({"report":id}))
        }).map_err(|_|ReportingError::Incomplete)?;
        validate()?;
        Ok(report)
    }
    pub fn end_run(&self, run: RunId) -> Result<usize, ReportingError> {
        let _lock = self.serial.lock().map_err(|_| ReportingError::Incomplete)?;
        let mut s = self
            .temporary
            .lock()
            .map_err(|_| ReportingError::Incomplete)?;
        let n = s.documents.len();
        s.documents.retain(|(r, _), _| *r != run);
        let removed = s
            .sizes
            .iter()
            .filter(|((r, _), _)| *r == run)
            .map(|(_, size)| *size)
            .sum::<usize>();
        s.total_bytes -= removed;
        s.sizes.retain(|(r, _), _| *r != run);
        s.operations.retain(|(r, _), _| *r != run);
        if s.closed.len() >= 64 && !s.closed.contains(&run) {
            return Err(ReportingError::Incomplete);
        }
        s.closed.insert(run);
        Ok(n - s.documents.len())
    }
}
impl ReportEditor {
    pub fn storage_generation(&self) -> u64 {
        self.stored.generation
    }
}
