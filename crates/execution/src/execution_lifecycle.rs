//! Execution-owned retirement and metadata cleanup. User-chosen output files
//! are independent copies; this module never deletes those filesystem paths.
use super::*;
use memoweave_domain::ports::*;
use memoweave_retrieval::EvidenceLocator;
#[cfg(windows)]
#[path = "execution_text_expiry.rs"]
mod text_expiry;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionDependency {
    pub source: SourceRef,
    pub revision: RevisionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<EvidenceLocator>,
}
pub fn execution_lifecycle_migration() -> Migration {
    Migration {
        owner: "EXE",
        version: 3,
        tables: &[
            "exe_source_denials",
            "exe_retired_runs",
            "exe_lifecycle_operations",
        ],
        sql: "CREATE TABLE exe_source_denials(source_key TEXT PRIMARY KEY); CREATE TABLE exe_retired_runs(run_id TEXT PRIMARY KEY); CREATE TABLE exe_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,run_ids_json TEXT NOT NULL,complete INTEGER NOT NULL);",
    }
}
pub type ExecutionLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
/// Root binds the actual ING affected-revision closure. An execution scope,
/// model-produced source list or Boolean in serialized input is not this port.
pub type ExecutionImpact = Arc<
    dyn Fn(&LifecycleCommand, &[ExecutionDependency]) -> Result<bool, DomainError> + Send + Sync,
>;
pub(crate) fn lifecycle_error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "execution.lifecycle.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}
impl ExecutionRuntime {
    pub(super) fn initial_lifecycle(
        reader: &ReadView,
    ) -> (bool, bool, BTreeSet<String>, BTreeSet<RunId>) {
        let tables=reader.query(|c|c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('exe_source_denials','exe_retired_runs','exe_lifecycle_operations')",[],|r|r.get::<_,i64>(0)));
        if matches!(tables, Ok(0)) {
            return (false, true, BTreeSet::new(), BTreeSet::new());
        }
        let state = (|| {
            if tables.ok() != Some(3) {
                return None;
            }
            let sources = reader
                .query(|c| {
                    c.query_map(
                        "SELECT source_key FROM exe_source_denials LIMIT 1000001",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                })
                .ok()?;
            let retired = reader
                .query(|c| {
                    c.query_map(
                        "SELECT run_id FROM exe_retired_runs LIMIT 1000001",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                })
                .ok()?;
            if sources.len() > 1000000
                || retired.len() > 1000000
                || sources.iter().any(|s| s.len() > 128)
            {
                return None;
            }
            let runs = retired
                .into_iter()
                .map(|s| serde_json::from_value(serde_json::Value::String(s)))
                .collect::<Result<BTreeSet<RunId>, _>>()
                .ok()?;
            Some((sources.into_iter().collect(), runs))
        })();
        state.map_or(
            (false, false, BTreeSet::new(), BTreeSet::new()),
            |(sources, runs)| (true, true, sources, runs),
        )
    }
    pub(super) fn sources_allowed(&self, r: &ExecutionRequest, answers: &[SourceRef]) -> bool {
        if !self.lifecycle_valid || !self.retired_runs.read().is_ok_and(|s| !s.contains(&r.run)) {
            return false;
        }
        self.denied_sources.read().is_ok_and(|s| {
            s.is_empty()
                || r.context
                    .evidence
                    .iter()
                    .map(|e| &e.reference.source)
                    .chain(r.context.facts.iter().flat_map(|f| &f.sources))
                    .chain(r.context.work_events.iter().flat_map(|e| &e.sources))
                    .chain(answers)
                    .all(|source| !s.contains(&source.idempotency_key()))
        })
    }
    pub(super) fn dependency_stamps(r: &ExecutionRequest) -> Option<Vec<ExecutionDependency>> {
        let dependencies = r
            .context
            .evidence
            .iter()
            .map(|e| ExecutionDependency {
                source: e.reference.source.clone(),
                revision: e.reference.source_revision.clone(),
                locator: Some(e.reference.locator.clone()),
            })
            .collect::<Vec<_>>();
        if r.context
            .facts
            .iter()
            .flat_map(|f| &f.sources)
            .chain(r.context.work_events.iter().flat_map(|e| &e.sources))
            .any(|source| !dependencies.iter().any(|d| &d.source == source))
        {
            None
        } else {
            Some(dependencies)
        }
    }
}
#[cfg(windows)]
pub struct ExecutionLifecyclePort {
    runtime: Arc<ExecutionRuntime>,
    artifacts: Arc<ArtifactStore>,
    gate: ExecutionLifecycleGate,
    impact: ExecutionImpact,
    serial: Mutex<()>,
}
#[cfg(windows)]
impl ExecutionLifecyclePort {
    pub fn new(
        runtime: Arc<ExecutionRuntime>,
        artifacts: Arc<ArtifactStore>,
        gate: ExecutionLifecycleGate,
        impact: ExecutionImpact,
    ) -> Self {
        Self {
            runtime,
            artifacts,
            gate,
            impact,
            serial: Mutex::new(()),
        }
    }
    fn ready(&self) -> bool {
        self.runtime.lifecycle_ready && self.runtime.lifecycle_valid && self.artifacts.lifecycle_ready()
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
            Err(lifecycle_error(c))
        } else {
            Ok(())
        }
    }
    fn rows(&self) -> Result<BTreeMap<RunId, RunRow>, ExecutionError> {
        let raw = self
            .runtime
            .reader
            .query(|db| {
                db.query_map("SELECT metadata_json FROM exe_runs LIMIT 10001", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(|_| ExecutionError::Persistence)?;
        if raw.len() > 10000 {
            return Err(ExecutionError::Persistence);
        }
        let mut rows = BTreeMap::new();
        for raw in raw {
            let row: RunRow = serde_json::from_str(&raw).map_err(|_| ExecutionError::Persistence)?;
            rows.insert(row.inspection.run, row);
        }
        for (id, entry) in self
            .runtime
            .runs
            .lock()
            .map_err(|_| ExecutionError::Persistence)?
            .iter()
        {
            rows.insert(*id, entry.row.clone());
        }
        Ok(rows)
    }
    fn affected(&self, c: &LifecycleCommand) -> Result<BTreeMap<RunId, RunRow>, DomainError> {
        let mut result = BTreeMap::new();
        for (id, row) in self.rows().map_err(|_| lifecycle_error(c))? {
            // Legacy or just-accepted, not-yet-bound answers have no complete
            // revision proof. Retire conservatively; never claim independence.
            let impacted = match &row.dependencies {
                Some(d) => (self.impact)(c, d)?,
                None => true,
            };
            if impacted {
                result.insert(id, row);
            }
        }
        Ok(result)
    }

    fn stop_retired(&self, ids: &[RunId]) -> Result<usize, ExecutionError> {
        let runtime = &self.runtime;
        for id in ids {
            let present = runtime.cancellations.lock()
                .map_err(|_| ExecutionError::Persistence)?.contains_key(id);
            if present {
                runtime.cancel(*id)?;
            }
        }
        let runs = runtime.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        Ok(ids.iter().filter(|id| runs.get(id).is_some_and(|r| r.active)).count())
    }

    fn forget_retired(&self, ids: &[RunId]) -> Result<(), ExecutionError> {
        let runtime = &self.runtime;
        let _edit = runtime.edits.lock().map_err(|_| ExecutionError::Persistence)?;
        let mut runs = runtime.runs.lock().map_err(|_| ExecutionError::Persistence)?;
        if ids.iter().any(|id| runs.get(id).is_some_and(|r| r.active)) {
            return Err(ExecutionError::Unavailable);
        }
        let mut flags = runtime.cancellations.lock().map_err(|_| ExecutionError::Persistence)?;
        for id in ids {
            runs.remove(id);
            flags.remove(id);
        }
        Ok(())
    }
}
#[cfg(windows)]
impl LifecycleParticipant for ExecutionLifecyclePort {
    fn module_id(&self) -> &'static str {
        "EXE"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let ready = self.ready();
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: ready,
            invalidate: ready,
            cleanup: ready,
            export: ready,
            reassess: ready,
            binary_only: false,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let rows = self.affected(c)?;
        self.check(c)?;
        Ok(rows
            .into_values()
            .map(|r| LifecycleDependency {
                object_id: EntityId::try_from(r.inspection.run.as_uuid()).unwrap(),
                revision: None,
                sources: r.source_refs,
                canonical_groups: vec![],
            })
            .collect())
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check(c)?;
        if !matches!(c.action, LifecycleAction::Export)
            || after.is_some()
            || !(1..=128).contains(&limit)
        {
            return Err(lifecycle_error(c));
        }
        // Business outputs migrate through ING/UND/RPT. Execution leases,
        // action bindings, native file handles and save ledgers never migrate.
        self.check(c)?;
        Ok(PortablePage {
            objects: vec![],
            next: None,
        })
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check(c)?;
        if !matches!(
            c.action,
            LifecycleAction::Delete | LifecycleAction::Exclude | LifecycleAction::Reindex
        ) {
            return Err(lifecycle_error(c));
        }
        let _serial = self.serial.lock().map_err(|_| lifecycle_error(c))?;
        let hash = digest(c).map_err(|_| lifecycle_error(c))?;
        let previous=self.runtime.reader.query(|db|db.query_row("SELECT input_hash,run_ids_json,complete FROM exe_lifecycle_operations WHERE operation_id=?1",[c.operation_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?))));
        let ids = match previous {
            Ok((old, raw, complete)) => {
                if old != hash {
                    return Err(lifecycle_error(c));
                }
                if complete {
                    self.check(c)?;
                    return Ok(LifecycleReceipt {
                        module_id: "EXE".into(),
                        operation_id: c.operation_id,
                        applied_epochs: c.scope.epochs.clone(),
                        remaining: 0,
                        complete: true,
                    });
                }
                serde_json::from_str::<Vec<RunId>>(&raw).map_err(|_| lifecycle_error(c))?
            }
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                self.affected(c)?.into_keys().collect()
            }
            Err(_) => return Err(lifecycle_error(c)),
        };
        if ids.len() > 10000 {
            return Err(lifecycle_error(c));
        }
        // Irreversible restriction precedes writer locks/native joins.
        self.runtime
            .retired_runs
            .write()
            .map_err(|_| lifecycle_error(c))?
            .extend(ids.iter().copied());
        if !matches!(c.action, LifecycleAction::Reindex) {
            self.runtime
                .denied_sources
                .write()
                .map_err(|_| lifecycle_error(c))?
                .extend(c.targets.iter().map(SourceRef::idempotency_key));
        }
        {
            let flags = self
                .runtime
                .cancellations
                .lock()
                .map_err(|_| lifecycle_error(c))?;
            for id in &ids {
                if let Some(flag) = flags.get(id) {
                    flag.store(true, Ordering::Release);
                }
            }
        }
        let prepare = CommandSpec {
            idempotency_key: format!("exe:lifecycle:retire:{}", c.operation_id),
            input_hash: hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.runtime
            .writer
            .command(
                &prepare,
                || {
                    if (self.gate)(c) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("execution_lifecycle_revoked".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO exe_lifecycle_operations VALUES(?1,?2,?3,0)",
                        rusqlite::params![
                            c.operation_id.to_string(),
                            hash,
                            serde_json::to_string(&ids).unwrap()
                        ],
                    )?;
                    for id in &ids {
                        tx.execute(
                            "INSERT OR IGNORE INTO exe_retired_runs VALUES(?1)",
                            [id.to_string()],
                        )?;
                    }
                    if !matches!(c.action, LifecycleAction::Reindex) {
                        for s in &c.targets {
                            tx.execute(
                                "INSERT OR IGNORE INTO exe_source_denials VALUES(?1)",
                                [s.idempotency_key()],
                            )?;
                        }
                    }
                    tx.emit(
                        "execution.lifecycle.retired",
                        json!({"operation_id":c.operation_id,"runs":ids.len()}),
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(|_| lifecycle_error(c))?;
        let remaining = self.stop_retired(&ids).map_err(|_| lifecycle_error(c))?;
        if remaining == 0 {
            self.forget_retired(&ids).map_err(|_| lifecycle_error(c))?;
            self.artifacts.erase_lifecycle_runs(c, &ids, &self.gate)?;
            let finish = CommandSpec {
                idempotency_key: format!("exe:lifecycle:finish:{}", c.operation_id),
                input_hash: hash,
                epochs: c.scope.epochs.clone(),
                compare_and_swap: vec![],
            };
            self.runtime.writer.command(&finish,||if(self.gate)(c){Ok(())}else{Err(StorageError::Rejected("execution_lifecycle_revoked".into()))},|tx|{for id in &ids{tx.execute("DELETE FROM exe_runs WHERE run_id=?1",[id.to_string()])?;}tx.execute("UPDATE exe_lifecycle_operations SET complete=1 WHERE operation_id=?1",[c.operation_id.to_string()])?;tx.emit("execution.lifecycle.cleaned",json!({"operation_id":c.operation_id,"independent_user_files_untouched":true}))?;Ok(json!(true))}).map_err(|_|lifecycle_error(c))?;
        }
        self.check(c)?;
        Ok(LifecycleReceipt {
            module_id: "EXE".into(),
            operation_id: c.operation_id,
            applied_epochs: c.scope.epochs.clone(),
            remaining: remaining as u64,
            complete: remaining == 0,
        })
    }
}
