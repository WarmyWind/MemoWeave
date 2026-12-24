//! Run state owns metadata only. The Root supplies the sole authorized dispatcher.
use crate::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::{Zeroize, Zeroizing};
#[path = "execution_lifecycle.rs"]
pub mod lifecycle;
pub use lifecycle::*;

pub type RunGate = Arc<dyn Fn(&ExecutionRequest, &[SourceRef]) -> bool + Send + Sync>;
pub type ResponseGate = Arc<dyn Fn(&BackendResponse, &ExecutionRequest) -> bool + Send + Sync>;
pub type ExecutionClock = Arc<dyn Fn() -> TimeMark + Send + Sync>;
pub type EventSink = Arc<dyn Fn(BackendEvent) + Send + Sync>;
pub type DraftDispatcher = Arc<
    dyn Fn(&ExecutionRequest, &[SourceRef], &AtomicBool, &dyn Fn() -> bool) -> DispatchOutcome
        + Send
        + Sync,
>;
/// Only a trusted Core dispatcher constructs these variants. A model's JSON
/// cannot request an approval or assert a trusted stop acknowledgement.
pub enum DispatchOutcome {
    Draft(BackendDraft),
    Clarification(String),
    Approval {
        description: String,
        action_sha256: String,
    },
    NotSent(String),
    StoppedAcknowledged,
    Unknown(String),
}
pub fn run_migration() -> Migration {
    Migration {
        owner: "EXE",
        version: 1,
        tables: &["exe_runs"],
        sql: include_str!("../migrations/001_runs.sql"),
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct RunRow {
    inspection: RunInspection,
    revision: u64,
    input_sha256: String,
    use_scope: UseScope,
    source_refs: Vec<SourceRef>,
    #[serde(default)]
    dependencies: Option<Vec<ExecutionDependency>>,
    pending: Option<DecisionBinding>,
    pending_is_approval: bool,
    answers: Vec<SourceRef>,
    responses: BTreeMap<RunId, String>,
    #[serde(default)]
    verified_formats: Vec<OutputFormat>,
    #[serde(default)]
    output_actions: Vec<(OutputFormat, RunId)>,
}
struct RunInput {
    request: ExecutionRequest,
}
impl Drop for RunInput {
    fn drop(&mut self) {
        self.request.output_stem.zeroize();
        self.request.context.goal.zeroize();
        for event in &mut self.request.context.work_events {
            event.contribution_extent.zeroize();
        }
        for fact in &mut self.request.context.facts {
            fact.text.zeroize();
        }
        for evidence in &mut self.request.context.evidence {
            if let Some(text) = &mut evidence.exact_text {
                text.zeroize();
            }
            if let Some(text) = &mut evidence.uncertainty {
                text.zeroize();
            }
        }
        for gap in &mut self.request.context.gaps {
            gap.description.zeroize();
        }
    }
}
struct Entry {
    row: RunRow,
    input: Arc<RunInput>,
    cancel: Arc<AtomicBool>,
    active: bool,
    draft: Option<BackendDraft>,
    #[cfg(windows)]
    unverified_output_actions: Vec<(OutputFormat, RunId)>,
}
pub struct ExecutionRuntime {
    probe: BackendProbe,
    writer: ModuleWriter,
    reader: ReadView,
    gate: RunGate,
    response_gate: ResponseGate,
    clock: ExecutionClock,
    dispatch: DraftDispatcher,
    events: EventSink,
    edits: Mutex<()>,
    runs: Mutex<BTreeMap<RunId, Entry>>,
    cancellations: Mutex<BTreeMap<RunId, Arc<AtomicBool>>>,
    lifecycle_ready: bool,
    lifecycle_valid: bool,
    denied_sources: RwLock<BTreeSet<String>>,
    retired_runs: RwLock<BTreeSet<RunId>>,
}
fn digest<T: Serialize>(value: &T) -> Result<String, ExecutionError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| ExecutionError::Invalid)?)
    ))
}
fn stable_code(code: &str) -> String {
    if code.len() <= 128
        && !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        code.into()
    } else {
        "backend_failure".into()
    }
}
impl ExecutionRuntime {
    pub(crate) fn handoff_request(&self, run: RunId) -> Result<ExecutionRequest, ExecutionError> {
        let runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get(&run).ok_or(ExecutionError::Unavailable)?;
        if !self.live(&entry.input, &entry.row.answers, &entry.cancel) {
            return Err(ExecutionError::Stale);
        }
        Ok(entry.input.request.clone())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        probe: BackendProbe,
        writer: ModuleWriter,
        reader: ReadView,
        gate: RunGate,
        response_gate: ResponseGate,
        clock: ExecutionClock,
        dispatch: DraftDispatcher,
        events: EventSink,
    ) -> Result<Self, ExecutionError> {
        probe.validate()?;
        if probe.status != ProbeStatus::Ready {
            return Err(ExecutionError::Unavailable);
        }
        Self::from_probe(
            probe,
            writer,
            reader,
            gate,
            response_gate,
            clock,
            dispatch,
            events,
        )
    }
    /// Cold cleanup never requires a configured Codex binary or authentication.
    /// This instance cannot prepare or dispatch a run.
    pub fn open_metadata(
        writer: ModuleWriter,
        reader: ReadView,
        clock: ExecutionClock,
        events: EventSink,
    ) -> Result<Self, ExecutionError> {
        let probe = BackendProbe {
            schema_version: 1,
            status: ProbeStatus::Unavailable,
            backend: None,
            gap_codes: vec!["backend_unconfigured".into()],
            fixture_artifact_sha256: None,
        };
        Self::from_probe(
            probe,
            writer,
            reader,
            Arc::new(|_, _| false),
            Arc::new(|_, _| false),
            clock,
            Arc::new(|_, _, _, _| DispatchOutcome::NotSent("backend_unconfigured".into())),
            events,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn from_probe(
        probe: BackendProbe,
        writer: ModuleWriter,
        reader: ReadView,
        gate: RunGate,
        response_gate: ResponseGate,
        clock: ExecutionClock,
        dispatch: DraftDispatcher,
        events: EventSink,
    ) -> Result<Self, ExecutionError> {
        probe.validate()?;
        let (lifecycle_ready, lifecycle_valid, denied_sources, retired_runs) =
            Self::initial_lifecycle(&reader);
        Ok(Self {
            probe,
            writer,
            reader,
            gate,
            response_gate,
            clock,
            dispatch,
            events,
            edits: Mutex::new(()),
            runs: Mutex::new(BTreeMap::new()),
            cancellations: Mutex::new(BTreeMap::new()),
            lifecycle_ready,
            lifecycle_valid,
            denied_sources: RwLock::new(denied_sources),
            retired_runs: RwLock::new(retired_runs),
        })
    }
    fn live(&self, input: &RunInput, answers: &[SourceRef], cancel: &AtomicBool) -> bool {
        self.probe.status == ProbeStatus::Ready
            && !cancel.load(Ordering::Acquire)
            && self.sources_allowed(&input.request, answers)
            && self
                .probe
                .backend
                .as_ref()
                .is_some_and(|backend| input.request.validate(backend, &(self.clock)()).is_ok())
            && (self.gate)(&input.request, answers)
    }
    fn load(&self, run: RunId) -> Result<Option<RunRow>, ExecutionError> {
        match self.reader.query(|c| {
            c.query_row(
                "SELECT metadata_json FROM exe_runs WHERE run_id=?1",
                [run.to_string()],
                |r| r.get::<_, String>(0),
            )
        }) {
            Ok(raw) => serde_json::from_str(&raw)
                .map(Some)
                .map_err(|_| ExecutionError::Persistence),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            _ => Err(ExecutionError::Persistence),
        }
    }
    fn save(
        &self,
        row: &mut RunRow,
        epochs: &Epochs,
        guard: impl Fn() -> bool,
    ) -> Result<(), ExecutionError> {
        if row.revision >= MAX_WIRE_INTEGER {
            return Err(ExecutionError::Invalid);
        }
        let expected = row.revision;
        row.revision += 1;
        if matches!(row.use_scope, UseScope::RunOnly { .. }) {
            return if guard() {
                Ok(())
            } else {
                row.revision = expected;
                Err(ExecutionError::Stale)
            };
        }
        let hash = digest(row)?;
        let spec = CommandSpec {
            idempotency_key: format!("exe:run:{}:{}", row.inspection.run, row.revision),
            input_hash: hash,
            epochs: epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("run:{}", row.inspection.run),
                expected_revision: expected,
            }],
        };
        let saved=self.writer.command(&spec,||if guard(){Ok(())}else{Err(StorageError::Rejected("run_gate_changed".into()))},|tx|{
            tx.execute("INSERT INTO exe_runs VALUES(?1,?2,?3) ON CONFLICT(run_id) DO UPDATE SET revision=excluded.revision,metadata_json=excluded.metadata_json",
                rusqlite::params![row.inspection.run.to_string(),row.revision as i64,serde_json::to_string(row).unwrap()])?;
            tx.emit("execution.run.changed",json!({"run":row.inspection.run,"status":row.inspection.status}))?;
            Ok(json!({"run":row.inspection.run,"revision":row.revision}))
        });
        if let Err(error) = saved {
            row.revision = expected;
            return Err(match error {
                StorageError::Conflict | StorageError::Rejected(_) => ExecutionError::Stale,
                _ => ExecutionError::Persistence,
            });
        }
        Ok(())
    }
    /// Core-only continuation after an already accepted clarification. A new
    /// context must be verified by the actual RunGate, include every answer,
    /// preserve the goal/scope and advance this query exactly once. No dispatch.
    pub fn refresh_clarified_context(
        &self,
        binding: &DecisionBinding,
        context: memoweave_retrieval::ContextPackage,
    ) -> Result<RunInspection, ExecutionError> {
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs
            .get_mut(&binding.run)
            .ok_or(ExecutionError::Unavailable)?;
        let last = entry.row.answers.last().ok_or(ExecutionError::Stale)?;
        let response = BackendResponse::Clarification {
            binding: binding.clone(),
            answer_source: last.clone(),
        };
        if entry.row.responses.get(&binding.request_id) != Some(&digest(&response)?)
            || entry.active
            || entry.draft.is_some()
            || entry.row.inspection.status != RunStatus::Prepared
            || entry.row.pending.is_some()
            || !entry.row.output_actions.is_empty()
            || binding.scope_revision != entry.input.request.scope.revision
            || entry
                .row
                .answers
                .iter()
                .any(|s| !context.evidence.iter().any(|e| &e.reference.source == s))
        {
            return Err(ExecutionError::Stale);
        }
        let mut request = entry.input.request.clone();
        request.context = context;
        let hash = digest(&request)?;
        if request.context.package_id == entry.input.request.context.package_id {
            return if entry.row.input_sha256 == hash
                && self.live(&entry.input, &entry.row.answers, &entry.cancel)
            {
                Ok(entry.row.inspection.clone())
            } else {
                Err(ExecutionError::Stale)
            };
        }
        let old = &entry.input.request.context;
        if binding.context_package != old.package_id
            || binding.query_revision != old.query_revision
            || request.context.query_id != old.query_id
            || Some(request.context.query_revision) != old.query_revision.checked_add(1)
            || request.context.goal != old.goal
            || request.context.epochs != old.epochs
            || request.context.use_scope != old.use_scope
            || request.context.evidence.len() > 64
            || serde_json::to_vec(&request)
                .map_err(|_| ExecutionError::Invalid)?
                .len()
                > 512 << 10
        {
            return Err(ExecutionError::Stale);
        }
        let input = Arc::new(RunInput { request });
        if !self.live(&input, &entry.row.answers, &entry.cancel) {
            return Err(ExecutionError::Stale);
        }
        let mut row = entry.row.clone();
        row.input_sha256 = hash;
        row.inspection.context_package = input.request.context.package_id;
        row.dependencies = Self::dependency_stamps(&input.request);
        row.source_refs.clear();
        for source in input
            .request
            .context
            .evidence
            .iter()
            .map(|e| &e.reference.source)
            .chain(input.request.context.facts.iter().flat_map(|f| &f.sources))
            .chain(
                input
                    .request
                    .context
                    .work_events
                    .iter()
                    .flat_map(|e| &e.sources),
            )
        {
            if !row.source_refs.contains(source) {
                row.source_refs.push(source.clone());
            }
        }
        let answers = row.answers.clone();
        self.save(&mut row, &input.request.scope.epochs, || {
            self.live(&input, &answers, &entry.cancel)
        })?;
        entry.row = row;
        entry.input = input;
        Ok(entry.row.inspection.clone())
    }
    /// Startup reconciliation does not send, resume or change backends. A run
    /// that was in flight cannot become a successful stop after process death.
    pub fn recover_unfinished(&self, epochs: &Epochs) -> Result<usize, ExecutionError> {
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        if !self
            .runs
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .is_empty()
        {
            return Err(ExecutionError::Invalid);
        }
        let mut count = 0;
        let mut cursor = String::new();
        loop {
            let rows=self.reader.query(|c|c.query_map("SELECT run_id,metadata_json FROM exe_runs WHERE run_id>?1 AND json_extract(metadata_json,'$.inspection.status') IN ('running','stopping') ORDER BY run_id LIMIT 250",[&cursor],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(|_|ExecutionError::Persistence)?;
            if rows.is_empty() {
                break;
            }
            for (key, raw) in rows {
                cursor = key;
                let mut row: RunRow =
                    serde_json::from_str(&raw).map_err(|_| ExecutionError::Persistence)?;
                row.inspection.status = RunStatus::Unknown;
                row.inspection.stop_acknowledged = false;
                row.inspection.gaps = vec!["process_restarted_outcome_unknown".into()];
                self.save(&mut row, epochs, || true)?;
                count += 1;
            }
        }
        Ok(count)
    }
    pub fn end_run(&self, run: RunId) -> Result<(), ExecutionError> {
        if !self
            .cancellations
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .contains_key(&run)
        {
            return Ok(());
        }
        self.cancel(run)?;
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        if runs.get(&run).is_some_and(|e| e.active) {
            return Err(ExecutionError::Unknown);
        }
        runs.remove(&run);
        self.cancellations
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .remove(&run);
        Ok(())
    }
    /// Core may retain this independent control handle before starting a run.
    /// Setting it is irreversible and needs no SQL or business-state lock.
    pub fn cancellation(&self, run: RunId) -> Result<Arc<AtomicBool>, ExecutionError> {
        self.cancellations
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .get(&run)
            .cloned()
            .ok_or(ExecutionError::Unavailable)
    }
    /// UI/artifact handoff uses this final serialization gate. Model content is
    /// never returned from the metadata-only inspect port.
    pub fn serialized_collect(&self, run: RunId) -> Result<Zeroizing<Vec<u8>>, ExecutionError> {
        let draft = self.collect(run)?;
        let bytes =
            Zeroizing::new(serde_json::to_vec(&draft).map_err(|_| ExecutionError::Invalid)?);
        let runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get(&run).ok_or(ExecutionError::Unavailable)?;
        if entry.draft.is_none() || !self.live(&entry.input, &entry.row.answers, &entry.cancel) {
            return Err(ExecutionError::Stale);
        }
        Ok(bytes)
    }
    /// A host save is part of the running operation. Cancellation immediately
    /// closes its live gate, but acknowledgement waits for host I/O to return.
    #[cfg(windows)]
    pub fn save_artifact(
        &self,
        run: RunId,
        action: RunId,
        format: OutputFormat,
        store: &ArtifactStore,
        root: &BoundOutputRoot,
    ) -> Result<VerifiedArtifact, ExecutionError> {
        let (input, answers, cancel, draft, prior_actions) = {
            let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
            let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
            let entry = runs.get_mut(&run).ok_or(ExecutionError::Unavailable)?;
            let saved_action =
                entry
                    .row
                    .output_actions
                    .iter()
                    .find_map(|(saved_format, saved_action)| {
                        (*saved_format == format).then_some(*saved_action)
                    });
            let unverified_action = entry.unverified_output_actions.iter().find_map(
                |(pending_format, pending_action)| {
                    (*pending_format == format).then_some(*pending_action)
                },
            );
            if unverified_action.is_some_and(|previous| previous != action) {
                return Err(ExecutionError::Unknown);
            }
            let recovering_same_action = entry.row.inspection.status == RunStatus::Unknown
                && unverified_action == Some(action);
            if entry.active
                || !(matches!(
                    entry.row.inspection.status,
                    RunStatus::Running | RunStatus::Partial | RunStatus::Completed
                ) || recovering_same_action)
                || !entry.input.request.scope.formats.contains(&format)
                // The first verified action owns this format for the run. Recovery
                // can read it back and create other formats that are still missing.
                || saved_action.is_some_and(|saved| saved != action)
                || (entry.row.inspection.status == RunStatus::Completed
                    && saved_action.is_none())
                || !self.live(&entry.input, &entry.row.answers, &entry.cancel)
            {
                return Err(ExecutionError::Stale);
            }
            let draft = entry.draft.clone().ok_or(ExecutionError::Unavailable)?;
            entry.active = true;
            (
                entry.input.clone(),
                entry.row.answers.clone(),
                entry.cancel.clone(),
                draft,
                entry.row.output_actions.clone(),
            )
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.save(&input.request, &draft, action, format, root, &|| {
                self.live(&input, &answers, &cancel)
            })
        }))
        .unwrap_or(Err(verification::ArtifactError::Unknown));
        let mut still_verified = vec![];
        let prior_count = prior_actions.iter().filter(|(f, _)| *f != format).count();
        if outcome.is_ok() {
            for (old_format, old_action) in prior_actions {
                if old_format != format
                    && store
                        .save(
                            &input.request,
                            &draft,
                            old_action,
                            old_format,
                            root,
                            &|| self.live(&input, &answers, &cancel),
                        )
                        .is_ok()
                {
                    still_verified.push(old_format);
                }
            }
        }
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get_mut(&run).ok_or(ExecutionError::Unavailable)?;
        entry.active = false;
        let mut row = entry.row.clone();
        let unverified_write = matches!(&outcome, Err(error) if !matches!(error, verification::ArtifactError::Collision));
        entry
            .unverified_output_actions
            .retain(|(previous, _)| *previous != format);
        if unverified_write {
            // A failed acknowledgement can leave a file on disk. Keep its
            // original action so recovery reaches the same artifact ledger row.
            entry.unverified_output_actions.push((format, action));
        }
        if cancel.load(Ordering::Acquire) {
            row.inspection.status = RunStatus::Stopped;
            row.inspection.stop_acknowledged = true;
            row.inspection.gaps = vec!["host_step_stopped_saved_files_may_remain".into()];
            entry.draft = None;
        } else if !self.live(&input, &answers, &cancel) {
            row.inspection.status = RunStatus::Failed;
            row.inspection.gaps = vec!["output_authorization_changed".into()];
        } else {
            match &outcome {
                Ok(proof) => {
                    if !row
                        .inspection
                        .artifact_ids
                        .contains(&proof.receipt().artifact)
                    {
                        row.inspection.artifact_ids.push(proof.receipt().artifact);
                    }
                    let prior_missing = still_verified.len() != prior_count;
                    row.verified_formats = still_verified;
                    row.verified_formats.push(format);
                    row.output_actions.retain(|(f, _)| *f != format);
                    row.output_actions.push((format, action));
                    if input
                        .request
                        .scope
                        .formats
                        .iter()
                        .all(|f| row.verified_formats.contains(f))
                    {
                        row.inspection.status = RunStatus::Completed;
                        row.inspection.gaps.clear();
                    } else {
                        row.inspection.status = if prior_missing {
                            RunStatus::Partial
                        } else {
                            RunStatus::Running
                        };
                        row.inspection.gaps = vec![
                            if prior_missing {
                                "previous_output_no_longer_verified"
                            } else {
                                "some_output_formats_pending"
                            }
                            .into(),
                        ];
                    }
                }
                Err(_) => {
                    row.inspection.status = if unverified_write && row.verified_formats.is_empty() {
                        RunStatus::Unknown
                    } else {
                        RunStatus::Partial
                    };
                    row.inspection.gaps = vec!["artifact_not_verified_inspect_before_retry".into()];
                }
            }
        }
        let success_commit = outcome.is_ok()
            && matches!(
                row.inspection.status,
                RunStatus::Completed | RunStatus::Running
            );
        if self
            .save(&mut row, &input.request.scope.epochs, || {
                !success_commit || self.live(&input, &answers, &cancel)
            })
            .is_err()
        {
            if outcome.is_ok() {
                entry.unverified_output_actions.push((format, action));
            }
            entry.row.inspection.status = RunStatus::Unknown;
            entry.row.inspection.stop_acknowledged = false;
            entry.row.inspection.gaps = vec!["host_state_commit_failed".into()];
            return Err(ExecutionError::Persistence);
        }
        entry.row = row;
        if !self.live(&input, &answers, &cancel) {
            return Err(ExecutionError::Stale);
        }
        outcome.map_err(|e| match e {
            verification::ArtifactError::Stale => ExecutionError::Stale,
            verification::ArtifactError::Persistence => ExecutionError::Persistence,
            _ => ExecutionError::Unknown,
        })
    }
}
impl ExecutionBackend for ExecutionRuntime {
    fn probe(&self) -> Result<BackendProbe, ExecutionError> {
        Ok(self.probe.clone())
    }
    fn prepare(&self, request: ExecutionRequest) -> Result<RunInspection, ExecutionError> {
        let backend = self
            .probe
            .backend
            .as_ref()
            .filter(|_| self.probe.status == ProbeStatus::Ready)
            .ok_or(ExecutionError::Unavailable)?;
        request.validate(backend, &(self.clock)())?;
        let encoded =
            Zeroizing::new(serde_json::to_vec(&request).map_err(|_| ExecutionError::Invalid)?);
        if encoded.len() > 512 << 10
            || !self.sources_allowed(&request, &[])
            || !(self.gate)(&request, &[])
        {
            return Err(ExecutionError::Stale);
        }
        let hash = format!("{:x}", Sha256::digest(encoded.as_slice()));
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        if let Some(old) = runs.get(&request.run) {
            return if old.row.input_sha256 == hash {
                Ok(old.row.inspection.clone())
            } else {
                Err(ExecutionError::Invalid)
            };
        }
        if matches!(request.scope.use_scope, UseScope::LongTerm)
            && let Some(row) = self.load(request.run)?
        {
            return if row.input_sha256 == hash {
                Ok(row.inspection)
            } else {
                Err(ExecutionError::Invalid)
            };
        }
        if runs.len() >= 64 {
            return Err(ExecutionError::Unavailable);
        }
        let mut sources = vec![];
        for reference in &request.context.evidence {
            if !sources.contains(&reference.reference.source) {
                sources.push(reference.reference.source.clone());
            }
        }
        for fact in &request.context.facts {
            for source in &fact.sources {
                if !sources.contains(source) {
                    sources.push(source.clone());
                }
            }
        }
        for event in &request.context.work_events {
            for source in &event.sources {
                if !sources.contains(source) {
                    sources.push(source.clone());
                }
            }
        }
        let mut row = RunRow {
            inspection: RunInspection {
                run: request.run,
                backend_id: request.backend_id.clone(),
                status: RunStatus::Prepared,
                context_package: request.context.package_id,
                scope_revision: request.scope.revision.clone(),
                stop_acknowledged: false,
                artifact_ids: vec![],
                gaps: vec![],
            },
            revision: 0,
            input_sha256: hash,
            use_scope: request.scope.use_scope.clone(),
            source_refs: sources,
            dependencies: Self::dependency_stamps(&request),
            pending: None,
            pending_is_approval: false,
            answers: vec![],
            responses: BTreeMap::new(),
            verified_formats: vec![],
            output_actions: vec![],
        };
        self.save(&mut row, &request.scope.epochs, || {
            self.sources_allowed(&request, &[]) && (self.gate)(&request, &[])
        })?;
        let result = row.inspection.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancellations
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .insert(request.run, cancel.clone());
        runs.insert(
            request.run,
            Entry {
                row,
                input: Arc::new(RunInput { request }),
                cancel,
                active: false,
                draft: None,
                #[cfg(windows)]
                unverified_output_actions: vec![],
            },
        );
        Ok(result)
    }
    fn start(&self, run: RunId) -> Result<RunInspection, ExecutionError> {
        let (input, answers, cancel) = {
            let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
            let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
            let entry = runs.get_mut(&run).ok_or(ExecutionError::Unavailable)?;
            if entry.draft.is_some() || entry.active {
                return Ok(entry.row.inspection.clone());
            }
            if entry.row.inspection.status != RunStatus::Prepared
                || !self.live(&entry.input, &entry.row.answers, &entry.cancel)
            {
                return Err(ExecutionError::Stale);
            }
            let mut row = entry.row.clone();
            row.inspection.status = RunStatus::Running;
            self.save(&mut row, &entry.input.request.scope.epochs, || {
                self.live(&entry.input, &entry.row.answers, &entry.cancel)
            })?;
            entry.row = row;
            entry.active = true;
            (
                entry.input.clone(),
                entry.row.answers.clone(),
                entry.cancel.clone(),
            )
        };
        (self.events)(BackendEvent::Started { run });
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.dispatch)(&input.request, &answers, &cancel, &|| {
                self.live(&input, &answers, &cancel)
            })
        }))
        .unwrap_or_else(|_| DispatchOutcome::Unknown("dispatcher_panicked".into()));
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get_mut(&run).ok_or(ExecutionError::Unavailable)?;
        let mut row = entry.row.clone();
        entry.active = false;
        let mut event = None;
        match outcome {
            DispatchOutcome::StoppedAcknowledged => {
                row.inspection.status = RunStatus::Stopped;
                row.inspection.stop_acknowledged = true;
                event = Some(BackendEvent::StopAcknowledged { run });
            }
            DispatchOutcome::Unknown(code) => {
                row.inspection.status = RunStatus::Unknown;
                row.inspection.gaps = vec![stable_code(&code)];
            }
            DispatchOutcome::NotSent(code) => {
                row.inspection.status = if cancel.load(Ordering::Acquire) {
                    RunStatus::Stopped
                } else {
                    RunStatus::Failed
                };
                row.inspection.stop_acknowledged = cancel.load(Ordering::Acquire);
                row.inspection.gaps = vec![stable_code(&code)];
            }
            _ if cancel.load(Ordering::Acquire) => {
                row.inspection.status = RunStatus::Stopped;
                row.inspection.stop_acknowledged = true;
                row.inspection.gaps = vec!["completed_turn_discarded_after_stop".into()];
                event = Some(BackendEvent::StopAcknowledged { run });
            }
            _ if !self.live(&input, &answers, &cancel) => {
                row.inspection.status = RunStatus::Failed;
                row.inspection.gaps = vec!["context_no_longer_authorized".into()];
            }
            DispatchOutcome::Draft(draft) => {
                if draft.input_package != input.request.context.package_id
                    || draft.ast.validate().is_err()
                {
                    row.inspection.status = RunStatus::Failed;
                    row.inspection.gaps = vec!["invalid_backend_draft".into()];
                } else {
                    entry.draft = Some(draft);
                    row.inspection.gaps = vec!["draft_ready_files_pending".into()];
                    event = Some(BackendEvent::DraftReady { run });
                }
            }
            DispatchOutcome::Clarification(question) => {
                if question.is_empty() || question.len() > 2048 || row.answers.len() >= 8 {
                    row.inspection.status = RunStatus::Failed;
                    row.inspection.gaps = vec!["invalid_clarification".into()];
                } else {
                    let binding = DecisionBinding {
                        request_id: RunId::new(),
                        run,
                        scope_revision: input.request.scope.revision.clone(),
                        context_package: input.request.context.package_id,
                        query_revision: input.request.context.query_revision,
                        action_sha256: digest(&question)?,
                        expires_at: input.request.scope.expires_at.clone(),
                    };
                    row.pending = Some(binding.clone());
                    row.pending_is_approval = false;
                    row.inspection.status = RunStatus::AwaitingClarification;
                    event = Some(BackendEvent::ClarificationNeeded {
                        binding,
                        question,
                        options: vec![],
                    });
                }
            }
            DispatchOutcome::Approval {
                description,
                action_sha256,
            } => {
                if description.is_empty()
                    || description.len() > 2048
                    || action_sha256.len() != 64
                    || !action_sha256.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    row.inspection.status = RunStatus::Failed;
                    row.inspection.gaps = vec!["invalid_approval_request".into()];
                } else {
                    let binding = DecisionBinding {
                        request_id: RunId::new(),
                        run,
                        scope_revision: input.request.scope.revision.clone(),
                        context_package: input.request.context.package_id,
                        query_revision: input.request.context.query_revision,
                        action_sha256,
                        expires_at: input.request.scope.expires_at.clone(),
                    };
                    row.pending = Some(binding.clone());
                    row.pending_is_approval = true;
                    row.inspection.status = RunStatus::AwaitingApproval;
                    event = Some(BackendEvent::ApprovalNeeded {
                        binding,
                        description,
                    });
                }
            }
        }
        if let Err(error) = self.save(&mut row, &input.request.scope.epochs, || true) {
            cancel.store(true, Ordering::Release);
            entry.draft = None;
            entry.row.inspection.status = RunStatus::Unknown;
            entry.row.inspection.stop_acknowledged = false;
            entry.row.inspection.gaps = vec!["run_state_commit_failed".into()];
            return Err(error);
        }
        entry.row = row;
        let result = entry.row.inspection.clone();
        drop(runs);
        drop(_edit);
        if let Some(event) = event
            && (self.gate)(&input.request, &answers)
        {
            (self.events)(event);
        }
        Ok(result)
    }
    fn respond(&self, response: BackendResponse) -> Result<RunInspection, ExecutionError> {
        let binding = match &response {
            BackendResponse::Decision { binding, .. }
            | BackendResponse::Clarification { binding, .. } => binding,
        };
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs
            .get_mut(&binding.run)
            .ok_or(ExecutionError::Unavailable)?;
        let hash = digest(&response)?;
        if !(self.response_gate)(&response, &entry.input.request)
            || !self.live(&entry.input, &entry.row.answers, &entry.cancel)
        {
            return Err(ExecutionError::Stale);
        }
        if let Some(old) = entry.row.responses.get(&binding.request_id) {
            return if old == &hash {
                Ok(entry.row.inspection.clone())
            } else {
                Err(ExecutionError::Invalid)
            };
        }
        if entry.row.responses.len() >= 32
            || entry
                .row
                .pending
                .as_ref()
                .is_none_or(|pending| digest(pending).ok() != digest(binding).ok())
            || binding.scope_revision != entry.input.request.scope.revision
            || binding.context_package != entry.input.request.context.package_id
            || binding.query_revision != entry.input.request.context.query_revision
            || (self.clock)().utc >= binding.expires_at.utc
        {
            return Err(ExecutionError::Stale);
        }
        let mut row = entry.row.clone();
        match &response {
            BackendResponse::Clarification { answer_source, .. } if !row.pending_is_approval => {
                row.answers.push(answer_source.clone());
                // The accepted source has not yet been bound to a refreshed
                // context. Lifecycle cleanup handles this conservatively.
                row.dependencies = None;
                row.inspection.status = RunStatus::Prepared;
            }
            BackendResponse::Decision { approved, .. } if row.pending_is_approval => {
                row.inspection.status = if *approved {
                    RunStatus::Prepared
                } else {
                    RunStatus::Stopped
                };
                row.inspection.stop_acknowledged = !*approved;
            }
            _ => return Err(ExecutionError::Invalid),
        }
        row.pending = None;
        row.responses.insert(binding.request_id, hash);
        let answers = row.answers.clone();
        self.save(&mut row, &entry.input.request.scope.epochs, || {
            self.live(&entry.input, &answers, &entry.cancel)
                && (self.response_gate)(&response, &entry.input.request)
        })?;
        entry.row = row;
        Ok(entry.row.inspection.clone())
    }
    fn cancel(&self, run: RunId) -> Result<RunInspection, ExecutionError> {
        // This atomic restriction precedes the writer lock and any disk work.
        let cancel = self.cancellation(run)?;
        cancel.store(true, Ordering::Release);
        let _edit = self.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get_mut(&run).ok_or(ExecutionError::Unavailable)?;
        if matches!(
            entry.row.inspection.status,
            RunStatus::Stopped
                | RunStatus::Completed
                | RunStatus::Partial
                | RunStatus::Failed
                | RunStatus::Unknown
        ) {
            return Ok(entry.row.inspection.clone());
        }
        let mut row = entry.row.clone();
        row.inspection.status = if entry.active {
            RunStatus::Stopping
        } else {
            RunStatus::Stopped
        };
        row.inspection.stop_acknowledged = !entry.active;
        if let Err(error) = self.save(&mut row, &entry.input.request.scope.epochs, || true) {
            entry.row.inspection.status = RunStatus::Stopping;
            entry.row.inspection.stop_acknowledged = false;
            entry.row.inspection.gaps = vec!["stop_state_commit_pending".into()];
            return Err(error);
        }
        entry.row = row;
        entry.draft = None;
        let result = entry.row.inspection.clone();
        drop(runs);
        drop(_edit);
        (self.events)(BackendEvent::StopRequested { run });
        Ok(result)
    }
    fn inspect(&self, run: RunId) -> Result<RunInspection, ExecutionError> {
        if let Some(entry) = self
            .runs
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .get(&run)
        {
            return Ok(entry.row.inspection.clone());
        }
        let mut row = self.load(run)?.ok_or(ExecutionError::Unavailable)?;
        row.inspection
            .gaps
            .push("context_not_retained_after_restart".into());
        Ok(row.inspection)
    }
    fn collect(&self, run: RunId) -> Result<BackendDraft, ExecutionError> {
        let runs = self.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        let entry = runs.get(&run).ok_or(ExecutionError::Unavailable)?;
        if !self.live(&entry.input, &entry.row.answers, &entry.cancel) {
            return Err(ExecutionError::Stale);
        }
        let draft = entry.draft.clone().ok_or(ExecutionError::Unavailable)?;
        if !self.live(&entry.input, &entry.row.answers, &entry.cancel) {
            return Err(ExecutionError::Stale);
        }
        Ok(draft)
    }
}
