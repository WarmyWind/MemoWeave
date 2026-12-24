//! Only run/boot/deadline/module metadata is persisted. No R1 content, names,
//! paths or source text. A new boot denies every old run before recovery.
use crate::{
    LifecycleError,
    retention::{DAY_MS, RetentionClock},
};
use memoweave_domain::*;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicI64, Ordering},
    sync::{Arc, Mutex, RwLock},
};

pub fn temporary_scope_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 4,
        tables: &["lif_temporary_runs"],
        sql: "CREATE TABLE lif_temporary_runs(run_id TEXT PRIMARY KEY,body_json TEXT NOT NULL);",
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemporaryState {
    Active,
    Closing,
    Closed,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemporaryRun {
    pub run: RunId,
    pub boot: BootId,
    pub created_ms: i64,
    pub deadline_ms: i64,
    pub state: TemporaryState,
    pub required_modules: Vec<String>,
    pub cleaned_modules: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TemporaryReceipt {
    pub run: RunId,
    pub closed: bool,
    pub complete: bool,
    pub pending_modules: Vec<String>,
}
pub trait TemporaryParticipant: Send + Sync {
    fn module_id(&self) -> &'static str;
    /// Cancel/join jobs and remove this run's RAM/files. Return true only after
    /// actual cleanup. Never return true for an unregistered consumer.
    fn end_run(&self, run: RunId) -> Result<bool, LifecycleError>;
}
pub struct TemporaryScopeRegistry {
    writer: ModuleWriter,
    clock: RetentionClock,
    boot: BootId,
    epochs: Epochs,
    now_floor: AtomicI64,
    runs: RwLock<BTreeMap<RunId, TemporaryRun>>,
    ports: BTreeMap<String, Arc<dyn TemporaryParticipant>>,
    serial: Mutex<()>,
}
fn fail(_: impl std::fmt::Display) -> LifecycleError {
    LifecycleError::Persistence
}
impl TemporaryScopeRegistry {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        boot: BootId,
        epochs: Epochs,
        clock: RetentionClock,
        ports: Vec<Arc<dyn TemporaryParticipant>>,
    ) -> Result<Self, LifecycleError> {
        epochs.validate().map_err(fail)?;
        let mut participants = BTreeMap::new();
        for port in ports {
            let id = port.module_id();
            if id.len() != 3
                || !id.bytes().all(|b| b.is_ascii_uppercase())
                || participants.insert(id.to_owned(), port).is_some()
            {
                return Err(LifecycleError::Invalid);
            }
        }
        let mut runs = BTreeMap::new();
        for body in reader
            .query(|c| {
                c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(fail)?
        {
            let run: TemporaryRun = serde_json::from_str(&body).map_err(fail)?;
            if run.deadline_ms <= run.created_ms
                || run.deadline_ms - run.created_ms > DAY_MS
                || run.required_modules.is_empty()
                || run.required_modules.len() > 22
            {
                return Err(LifecycleError::Invalid);
            }
            runs.insert(run.run, run);
        }
        Ok(Self {
            writer,
            clock,
            boot,
            epochs,
            now_floor: AtomicI64::new(0),
            runs: RwLock::new(runs),
            ports: participants,
            serial: Mutex::new(()),
        })
    }
    fn now(&self) -> i64 {
        let now = (self.clock)();
        self.now_floor.fetch_max(now, Ordering::SeqCst).max(now)
    }
    fn persist(&self, run: &TemporaryRun, guard: &dyn Fn() -> bool) -> Result<(), LifecycleError> {
        let body = serde_json::to_string(run).map_err(fail)?;
        let hash = format!("{:x}", Sha256::digest(body.as_bytes()));
        let spec = CommandSpec {
            idempotency_key: format!("lif:temporary:{}:{hash}", run.run),
            input_hash: hash,
            epochs: self.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if guard(){Ok(())}else{Err(StorageError::Rejected("temporary-scope-revoked".into()))},|tx|{tx.execute("INSERT INTO lif_temporary_runs VALUES(?1,?2) ON CONFLICT(run_id) DO UPDATE SET body_json=excluded.body_json",[run.run.to_string(),body])?;Ok(json!(true))}).map_err(fail)?;
        Ok(())
    }
    /// IDs are created here, not supplied by model/UI or reused after close.
    pub fn open(
        &self,
        required_modules: Vec<String>,
        live: &dyn Fn() -> bool,
    ) -> Result<RunId, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        if !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        let modules = required_modules.into_iter().collect::<BTreeSet<_>>();
        if modules.is_empty()
            || modules.len() > 22
            || modules.iter().any(|id| !self.ports.contains_key(id))
        {
            return Err(LifecycleError::Unsupported);
        }
        let now = self.now();
        if now < 0
            || self
                .runs
                .read()
                .map_err(fail)?
                .values()
                .filter(|r| r.state != TemporaryState::Closed)
                .count()
                >= 64
        {
            return Err(LifecycleError::Invalid);
        }
        let run = TemporaryRun {
            run: RunId::new(),
            boot: self.boot,
            created_ms: now,
            deadline_ms: now.checked_add(DAY_MS).ok_or(LifecycleError::Invalid)?,
            state: TemporaryState::Active,
            required_modules: modules.into_iter().collect(),
            cleaned_modules: vec![],
        };
        self.persist(&run, live)?;
        self.runs
            .write()
            .map_err(fail)?
            .insert(run.run, run.clone());
        Ok(run.run)
    }
    /// Bounded pure gate, safe to call from a provider's final commit guard.
    pub fn allows(&self, id: RunId) -> bool {
        let now = self.now();
        self.runs.read().is_ok_and(|runs| {
            runs.get(&id).is_some_and(|r| {
                r.boot == self.boot && r.state == TemporaryState::Active && r.deadline_ms > now
            })
        })
    }
    pub fn pending_cleanup(&self) -> Result<Vec<RunId>, LifecycleError> {
        let now = self.now();
        Ok(self
            .runs
            .read()
            .map_err(fail)?
            .values()
            .filter(|r| {
                r.state != TemporaryState::Closed
                    && (r.boot != self.boot
                        || r.state == TemporaryState::Closing
                        || r.deadline_ms <= now)
            })
            .map(|r| r.run)
            .collect())
    }
    /// Root shutdown must restrict and close every still-owned scope, including
    /// scopes whose deadline has not arrived. IDs carry no content authority.
    pub fn open_runs(&self) -> Result<Vec<RunId>, LifecycleError> {
        Ok(self
            .runs
            .read()
            .map_err(fail)?
            .values()
            .filter(|r| r.state != TemporaryState::Closed)
            .map(|r| r.run)
            .collect())
    }
    /// Stop read/write authorization before requesting job cancellation and
    /// joining workers. Provider cleanup and its receipt remain in `close`.
    pub fn invalidate(&self, id: RunId) -> Result<(), LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        let mut run = self
            .runs
            .read()
            .map_err(fail)?
            .get(&id)
            .cloned()
            .ok_or(LifecycleError::Invalid)?;
        if run.state == TemporaryState::Closed {
            return Ok(());
        }
        run.state = TemporaryState::Closing;
        self.runs.write().map_err(fail)?.insert(id, run.clone());
        self.persist(&run, &|| true)
    }
    pub fn close(&self, id: RunId) -> Result<TemporaryReceipt, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        let mut run = self
            .runs
            .read()
            .map_err(fail)?
            .get(&id)
            .cloned()
            .ok_or(LifecycleError::Invalid)?;
        if run.state == TemporaryState::Closed {
            return Ok(TemporaryReceipt {
                run: id,
                closed: true,
                complete: true,
                pending_modules: vec![],
            });
        }
        // Invalidate authorization before calling providers or a disk writer.
        run.state = TemporaryState::Closing;
        self.runs.write().map_err(fail)?.insert(id, run.clone());
        self.persist(&run, &|| true)?;
        for module in &run.required_modules {
            if run.cleaned_modules.contains(module) {
                continue;
            }
            if let Some(port) = self.ports.get(module)
                && matches!(port.end_run(id), Ok(true))
            {
                run.cleaned_modules.push(module.clone());
                self.persist(&run, &|| true)?;
                self.runs.write().map_err(fail)?.insert(id, run.clone());
            }
        }
        let pending = run
            .required_modules
            .iter()
            .filter(|m| !run.cleaned_modules.contains(m))
            .cloned()
            .collect::<Vec<_>>();
        if pending.is_empty() {
            run.state = TemporaryState::Closed;
            self.persist(&run, &|| true)?;
            self.runs.write().map_err(fail)?.insert(id, run);
        }
        Ok(TemporaryReceipt {
            run: id,
            closed: true,
            complete: pending.is_empty(),
            pending_modules: pending,
        })
    }
    pub fn recover(&self) -> Result<Vec<TemporaryReceipt>, LifecycleError> {
        self.pending_cleanup()?
            .into_iter()
            .map(|run| self.close(run))
            .collect()
    }
}
