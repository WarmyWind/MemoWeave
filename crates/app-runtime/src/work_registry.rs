//! Root-owned synchronous work lifetimes. A cancellation request is not a join.
use memoweave_domain::RunId;
use memoweave_policy::UseScope;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub type WorkGate = Arc<dyn Fn() -> bool + Send + Sync>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkError {
    #[error("work authority is no longer current")]
    Cancelled,
    #[error("owned work is still stopping")]
    Pending,
    #[error("owned work capacity is exhausted")]
    Capacity,
    #[error("owned work state unavailable")]
    Unavailable,
}
#[derive(Clone)]
pub struct WorkPermit {
    cancelled: Arc<AtomicBool>,
    gate: WorkGate,
}
impl WorkPermit {
    pub fn is_live(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire) && (self.gate)()
    }
    /// Pass to the native client; that client must terminate and wait for its
    /// own child before the execute closure returns.
    pub fn cancellation(&self) -> &AtomicBool {
        &self.cancelled
    }
    pub(crate) fn cancellation_signal(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }
}
struct Entry {
    scope: UseScope,
    cancelled: Arc<AtomicBool>,
    kind: WorkKind,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WorkKind {
    Processing,
    Agent,
}
#[derive(Default)]
struct State {
    active: BTreeMap<RunId, Entry>,
    closed_runs: BTreeSet<RunId>,
    draining: bool,
    suspended: bool,
}
impl State {
    fn draining_or_suspended(&self) -> bool {
        self.draining || self.suspended
    }
}
pub struct RootWorkRegistry {
    state: Mutex<State>,
    changed: Condvar,
    capacity: usize,
    stopped: Arc<AtomicBool>,
}
struct OwnedWork {
    owner: Arc<RootWorkRegistry>,
    id: RunId,
}
impl Drop for OwnedWork {
    fn drop(&mut self) {
        if let Ok(mut state) = self.owner.state.lock() {
            state.active.remove(&self.id);
            self.owner.changed.notify_all();
        }
    }
}
impl RootWorkRegistry {
    pub fn new(capacity: usize) -> Result<Arc<Self>, WorkError> {
        Self::with_stop_signal(capacity, Arc::new(AtomicBool::new(false)))
    }
    pub fn with_stop_signal(
        capacity: usize,
        stopped: Arc<AtomicBool>,
    ) -> Result<Arc<Self>, WorkError> {
        if !(1..=1024).contains(&capacity) {
            return Err(WorkError::Capacity);
        }
        Ok(Arc::new(Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            capacity,
            stopped,
        }))
    }
    /// Root adapters bind their actual job/source/POL gate, execute the native
    /// client here, and join every child before returning. No serialized input
    /// can mint a permit. The result is suppressed after cancellation.
    pub fn execute<T>(
        self: &Arc<Self>,
        scope: UseScope,
        gate: WorkGate,
        work: impl FnOnce(WorkPermit) -> T,
    ) -> Result<T, WorkError> {
        self.execute_kind(WorkKind::Processing, scope, gate, work)
    }
    pub fn execute_agent<T>(
        self: &Arc<Self>,
        scope: UseScope,
        gate: WorkGate,
        work: impl FnOnce(WorkPermit) -> T,
    ) -> Result<T, WorkError> {
        self.execute_kind(WorkKind::Agent, scope, gate, work)
    }
    fn execute_kind<T>(
        self: &Arc<Self>,
        kind: WorkKind,
        scope: UseScope,
        gate: WorkGate,
        work: impl FnOnce(WorkPermit) -> T,
    ) -> Result<T, WorkError> {
        if self.stopped.load(Ordering::Acquire) || !gate() {
            return Err(WorkError::Cancelled);
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let id = RunId::new();
        {
            let mut state = self.state.lock().map_err(|_| WorkError::Unavailable)?;
            if state.draining
                || state.suspended
                || self.stopped.load(Ordering::Acquire)
                || matches!(&scope,UseScope::RunOnly{run_id} if state.closed_runs.contains(run_id))
            {
                return Err(WorkError::Cancelled);
            }
            if state.active.len() >= self.capacity {
                return Err(WorkError::Capacity);
            }
            state.active.insert(
                id,
                Entry {
                    scope,
                    cancelled: cancelled.clone(),
                    kind,
                },
            );
        }
        let _owned = OwnedWork {
            owner: self.clone(),
            id,
        };
        let stopped = self.stopped.clone();
        let gate: WorkGate = Arc::new(move || !stopped.load(Ordering::Acquire) && gate());
        let permit = WorkPermit { cancelled, gate };
        if !permit.is_live() {
            return Err(WorkError::Cancelled);
        }
        let result = work(permit.clone());
        if !permit.is_live() {
            return Err(WorkError::Cancelled);
        }
        Ok(result)
    }
    pub fn active_count(&self) -> Result<usize, WorkError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| WorkError::Unavailable)?
            .active
            .len())
    }
    pub fn active_kind_count(&self, kind: WorkKind) -> Result<usize, WorkError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| WorkError::Unavailable)?
            .active
            .values()
            .filter(|e| e.kind == kind)
            .count())
    }
    /// Technical acknowledgement only; unrelated RunOnly questions must not
    /// keep withdrawn long-term job notices in "cancelling" indefinitely.
    pub(crate) fn long_term_active_count(&self) -> Result<usize, WorkError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| WorkError::Unavailable)?
            .active
            .values()
            .filter(|entry| entry.scope == UseScope::LongTerm)
            .count())
    }
    /// Restrictive cancellation state only; never grants source/model access.
    pub fn allows_run(&self, run: RunId) -> bool {
        self.state.lock().is_ok_and(|s| {
            !s.draining
                && !s.suspended
                && !self.stopped.load(Ordering::Acquire)
                && !s.closed_runs.contains(&run)
        })
    }
    pub fn is_draining(&self) -> Result<bool, WorkError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| WorkError::Unavailable)?
            .draining_or_suspended()
            || self.stopped.load(Ordering::Acquire))
    }
    /// Emergency stop closes admission immediately and keeps it closed after
    /// current owners join. Ordinary cancellation cannot silently reopen it.
    pub fn suspend(&self) -> Result<(), WorkError> {
        let mut state = self.state.lock().map_err(|_| WorkError::Unavailable)?;
        state.suspended = true;
        for entry in state.active.values() {
            entry.cancelled.store(true, Ordering::Release);
        }
        Ok(())
    }
    /// Explicit native resume only reopens admission; old permits stay revoked.
    pub fn resume(&self) -> Result<(), WorkError> {
        let mut state = self.state.lock().map_err(|_| WorkError::Unavailable)?;
        if state.draining || !state.active.is_empty() {
            return Err(WorkError::Pending);
        }
        state.suspended = false;
        Ok(())
    }
    /// Conservative global invalidation: independent work also stops. A timed
    /// out wait keeps new work blocked; retry after real worker completion.
    pub fn cancel_all_and_wait(&self, timeout: Duration) -> Result<(), WorkError> {
        self.cancel_and_wait(None, timeout)
    }
    pub fn close_run_and_wait(&self, run: RunId, timeout: Duration) -> Result<(), WorkError> {
        self.cancel_and_wait(Some(run), timeout)
    }
    fn cancel_and_wait(&self, run: Option<RunId>, timeout: Duration) -> Result<(), WorkError> {
        if timeout > Duration::from_secs(5) {
            return Err(WorkError::Unavailable);
        }
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().map_err(|_| WorkError::Unavailable)?;
        if let Some(run) = run {
            if state.closed_runs.len() >= 65536 && !state.closed_runs.contains(&run) {
                return Err(WorkError::Capacity);
            }
            state.closed_runs.insert(run);
        } else {
            state.draining = true;
        }
        let matches = |e: &Entry| {
            run.is_none() || matches!(e.scope,UseScope::RunOnly{run_id} if Some(run_id)==run)
        };
        for e in state.active.values().filter(|e| matches(e)) {
            e.cancelled.store(true, Ordering::Release);
        }
        while state.active.values().any(matches) {
            let now = Instant::now();
            if now >= deadline {
                return Err(WorkError::Pending);
            }
            let (next, _) = self
                .changed
                .wait_timeout(state, deadline - now)
                .map_err(|_| WorkError::Unavailable)?;
            state = next;
        }
        if run.is_none() {
            state.draining = false;
        }
        Ok(())
    }
}
