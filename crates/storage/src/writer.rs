use crate::{
    PASSIVE_CHECKPOINT_COMMIT_INTERVAL, PASSIVE_CHECKPOINT_WAL_BYTES, Result, Shared, Storage,
    StorageError,
};
use memoweave_domain::Epochs;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, Params, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Scheduling hint for single-writer SQLite commands. Background ingestion/indexing
/// yields briefly to queued interactive mutations with anti-starvation bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePriority {
    Interactive,
    Background,
}

const MAX_CONSECUTIVE_INTERACTIVE_AHEAD_OF_BG: usize = 8;
const BACKGROUND_YIELD_STEP: Duration = Duration::from_millis(25);
const BACKGROUND_MAX_TOTAL_YIELD: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompareAndSwap {
    pub entity_key: String,
    pub expected_revision: u64,
}

/// An existing revision from a portable library. A restore can seed a new
/// module-owned revision key; normal commands continue advancing it by one.
pub struct InitialRevision {
    pub entity_key: String,
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub idempotency_key: String,
    pub input_hash: String,
    pub epochs: Epochs,
    pub compare_and_swap: Vec<CompareAndSwap>,
}

/// Bound to one registered module by the OPS composition root. Consumers never receive Storage.
pub struct ModuleWriter {
    owner: String,
    storage: Storage,
}
impl Clone for ModuleWriter {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner.clone(),
            storage: Storage {
                shared: self.storage.shared.clone(),
            },
        }
    }
}
impl ModuleWriter {
    pub fn owner(&self) -> &str {
        &self.owner
    }
    /// Obtain the sequence for a later snapshot-bound command without exposing
    /// the store or other modules' writable state.
    pub fn memory_seq(&self) -> Result<u64> {
        self.storage.memory_seq()
    }
    pub fn command(
        &self,
        spec: &CommandSpec,
        guard: impl Fn() -> Result<()>,
        apply: impl FnOnce(&TxContext<'_>) -> Result<Value>,
    ) -> Result<CommitReceipt> {
        self.storage.command_owned(
            &self.owner,
            spec,
            None,
            &[],
            WritePriority::Interactive,
            guard,
            apply,
        )
    }
    /// Background/bulk indexing mutation that yields cleanly to interactive writes
    /// while preserving anti-starvation bounds and full single-writer isolation.
    pub fn command_background(
        &self,
        spec: &CommandSpec,
        guard: impl Fn() -> Result<()>,
        apply: impl FnOnce(&TxContext<'_>) -> Result<Value>,
    ) -> Result<CommitReceipt> {
        self.storage.command_owned(
            &self.owner,
            spec,
            None,
            &[],
            WritePriority::Background,
            guard,
            apply,
        )
    }
    /// Bind a mutation to the committed sequence of a previously read scope.
    /// An exact committed replay still returns its prior receipt.
    pub fn command_at_memory_seq(
        &self,
        spec: &CommandSpec,
        expected_memory_seq: u64,
        guard: impl Fn() -> Result<()>,
        apply: impl FnOnce(&TxContext<'_>) -> Result<Value>,
    ) -> Result<CommitReceipt> {
        self.storage.command_owned(
            &self.owner,
            spec,
            Some(expected_memory_seq),
            &[],
            WritePriority::Interactive,
            guard,
            apply,
        )
    }

    pub fn restore_command(
        &self,
        spec: &CommandSpec,
        revisions: &[InitialRevision],
        guard: impl Fn() -> Result<()>,
        apply: impl FnOnce(&TxContext<'_>) -> Result<Value>,
    ) -> Result<CommitReceipt> {
        self.storage.command_owned(
            &self.owner,
            spec,
            None,
            revisions,
            WritePriority::Interactive,
            guard,
            apply,
        )
    }
}

#[cfg(feature = "fault-injection")]
fn failpoint(point: &str) {
    if std::env::var("MEMOWEAVE_STORAGE_FAILPOINT").as_deref() == Ok(point) {
        std::process::exit(71);
    }
}
#[cfg(not(feature = "fault-injection"))]
fn failpoint(_: &str) {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub memory_seq: u64,
    pub result: Value,
    pub replayed: bool,
}

pub struct TxContext<'a> {
    connection: &'a Connection,
    events: RefCell<Vec<(String, Value)>>,
}
impl TxContext<'_> {
    pub fn query_map<T>(
        &self,
        sql: &str,
        params: impl Params,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut stmt = self.connection.prepare_cached(sql)?;
        let rows = stmt.query_map(params, map)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn execute(&self, sql: &str, params: impl Params) -> Result<usize> {
        let mut stmt = self.connection.prepare_cached(sql)?;
        Ok(stmt.execute(params)?)
    }
    pub fn query_row<T>(
        &self,
        sql: &str,
        params: impl Params,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let mut stmt = self.connection.prepare_cached(sql)?;
        Ok(stmt.query_row(params, map)?)
    }
    pub fn emit(&self, topic: &str, payload: Value) -> Result<()> {
        if !topic.contains('.') || topic.len() > 128 || self.events.borrow().len() >= 1000 {
            return Err(StorageError::Rejected("invalid outbox event".into()));
        }
        self.events.borrow_mut().push((topic.into(), payload));
        Ok(())
    }
}

/// Ensures the per-module SQLite authorizer is ALWAYS cleared and the prepared
/// statement cache is ALWAYS flushed on scope exit (normal return, error, or panic)
/// so one module can NEVER reuse a statement authorized for a different owner.
struct ScopedAuthorizerGuard<'a>(&'a Connection);
impl Drop for ScopedAuthorizerGuard<'_> {
    fn drop(&mut self) {
        let _ = self
            .0
            .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
        self.0.flush_prepared_statement_cache();
    }
}

/// Leaf-locked interactive waiter guard. Declared BEFORE acquiring `shared.connection`
/// so Rust's reverse drop order ALWAYS releases `connection` before notifying waiters.
struct InteractiveWaiterGuard<'a>(&'a Shared);
impl Drop for InteractiveWaiterGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut st) = self.0.priority_state.lock() {
            st.interactive_waiters = st.interactive_waiters.saturating_sub(1);
            if st.interactive_waiters == 0 {
                st.consecutive_interactive = 0;
            } else {
                st.consecutive_interactive = st.consecutive_interactive.saturating_add(1);
            }
            self.0
                .interactive_waiters_hint
                .store(st.interactive_waiters, Ordering::Release);
            self.0.priority_cv.notify_all();
        }
    }
}

pub fn hot_path_indexes_migration() -> crate::Migration {
    crate::Migration {
        owner: "STO",
        version: 4,
        tables: &[],
        sql: "CREATE INDEX IF NOT EXISTS sto_commands_owner_seq_idx ON sto_commands(owner, memory_seq);
              CREATE INDEX IF NOT EXISTS sto_outbox_topic_seq_idx ON sto_outbox(topic, memory_seq);",
    }
}

pub(crate) fn migration() -> crate::Migration {
    crate::Migration {owner:"STO",version:1,tables:&["sto_commit_state","sto_commands","sto_revisions","sto_outbox","sto_outbox_receipts"],sql:"CREATE TABLE IF NOT EXISTS sto_commit_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1), memory_seq INTEGER NOT NULL); INSERT OR IGNORE INTO sto_commit_state VALUES(1,0);
      CREATE TABLE IF NOT EXISTS sto_commands(command_key TEXT PRIMARY KEY,owner TEXT NOT NULL,input_hash TEXT NOT NULL,memory_seq INTEGER NOT NULL,result_json TEXT NOT NULL,policy_epoch INTEGER NOT NULL,deletion_epoch INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS sto_revisions(owner TEXT NOT NULL,entity_key TEXT NOT NULL,revision INTEGER NOT NULL,PRIMARY KEY(owner,entity_key));
      CREATE TABLE IF NOT EXISTS sto_outbox(event_key TEXT PRIMARY KEY,memory_seq INTEGER NOT NULL,topic TEXT NOT NULL,payload_json TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS sto_outbox_seq ON sto_outbox(memory_seq);
      CREATE TABLE IF NOT EXISTS sto_outbox_receipts(consumer TEXT NOT NULL,event_key TEXT NOT NULL REFERENCES sto_outbox(event_key),PRIMARY KEY(consumer,event_key));"}
}

fn owner_authorizer(
    owner: String,
) -> impl FnMut(AuthContext<'_>) -> Authorization + Send + 'static {
    let prefix = owner.to_lowercase() + "_";
    move |ctx| {
        let owned = |table: &str| table.starts_with(&prefix);
        match ctx.action {
            AuthAction::Read { table_name, .. }
                if owned(table_name) || table_name == "sqlite_master" =>
            {
                Authorization::Allow
            }
            AuthAction::Insert { table_name } | AuthAction::Delete { table_name }
                if owned(table_name) =>
            {
                Authorization::Allow
            }
            AuthAction::Update { table_name, .. } if owned(table_name) => Authorization::Allow,
            AuthAction::Select | AuthAction::Recursive => Authorization::Allow,
            AuthAction::Pragma {
                pragma_name,
                pragma_value: None,
            } if pragma_name.eq_ignore_ascii_case("data_version") => Authorization::Allow,
            AuthAction::Function { function_name }
                if ![
                    "readfile",
                    "writefile",
                    "load_extension",
                    "sqlcipher_export",
                ]
                .contains(&function_name) =>
            {
                Authorization::Allow
            }
            _ => Authorization::Deny,
        }
    }
}

impl Storage {
    pub fn module_writer(&self, owner: &str) -> Result<ModuleWriter> {
        if owner != "STO" && !self.shared.owners.values().any(|o| o == owner) {
            return Err(StorageError::Rejected("unregistered module owner".into()));
        }
        Ok(ModuleWriter {
            owner: owner.into(),
            storage: Self {
                shared: self.shared.clone(),
            },
        })
    }
    fn enter_write_priority(&self, priority: WritePriority) -> Option<InteractiveWaiterGuard<'_>> {
        match priority {
            WritePriority::Interactive => {
                if let Ok(mut st) = self.shared.priority_state.lock() {
                    st.interactive_waiters = st.interactive_waiters.saturating_add(1);
                    self.shared
                        .interactive_waiters_hint
                        .store(st.interactive_waiters, Ordering::Release);
                }
                Some(InteractiveWaiterGuard(&self.shared))
            }
            WritePriority::Background => {
                let deadline = Instant::now() + BACKGROUND_MAX_TOTAL_YIELD;
                if let Ok(mut st) = self.shared.priority_state.lock() {
                    while st.interactive_waiters > 0 {
                        if st.consecutive_interactive >= MAX_CONSECUTIVE_INTERACTIVE_AHEAD_OF_BG {
                            st.consecutive_interactive = 0;
                            break;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        self.shared
                            .telemetry
                            .background_yields
                            .fetch_add(1, Ordering::Relaxed);
                        let step = (deadline - now).min(BACKGROUND_YIELD_STEP);
                        match self.shared.priority_cv.wait_timeout(st, step) {
                            Ok((next, _)) => st = next,
                            Err(_) => break,
                        }
                    }
                }
                None
            }
        }
    }

    fn maybe_passive_checkpoint_locked(&self, conn: &Connection) {
        let count = self
            .shared
            .telemetry
            .commits_since_checkpoint
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        if count % PASSIVE_CHECKPOINT_COMMIT_INTERVAL != 0 {
            return;
        }
        if self.shared.interactive_waiters_hint.load(Ordering::Acquire) > 0 {
            return;
        }
        let mut wal_os = self.shared.path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_bytes = std::fs::metadata(std::path::PathBuf::from(wal_os))
            .map(|m| m.len())
            .unwrap_or(0);
        if wal_bytes < PASSIVE_CHECKPOINT_WAL_BYTES {
            return;
        }
        if conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                r.get::<_, i64>(0)
            })
            .is_ok()
        {
            self.shared
                .telemetry
                .passive_checkpoints
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The guard checks policy/deletion/revisions at start AND commit. It may
    /// use bounded ReadView leases for external dependencies, which see committed
    /// state. It must never re-enter a writer or perform model/network work.
    #[allow(clippy::too_many_arguments)]
    fn command_owned(
        &self,
        owner: &str,
        spec: &CommandSpec,
        expected_memory_seq: Option<u64>,
        initial_revisions: &[InitialRevision],
        priority: WritePriority,
        guard: impl Fn() -> Result<()>,
        apply: impl FnOnce(&TxContext<'_>) -> Result<Value>,
    ) -> Result<CommitReceipt> {
        use memoweave_domain::Validate;
        spec.epochs
            .validate()
            .map_err(|e| StorageError::Rejected(e.to_string()))?;
        if owner.len() != 3
            || !owner.bytes().all(|b| b.is_ascii_uppercase())
            || spec.idempotency_key.is_empty()
            || spec.idempotency_key.len() > 512
            || spec.input_hash.len() != 64
            || !spec.input_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(StorageError::Rejected("invalid command identity".into()));
        }
        let mut revision_keys = std::collections::BTreeSet::new();
        for condition in &spec.compare_and_swap {
            if condition.expected_revision >= memoweave_domain::MAX_WIRE_INTEGER
                || condition.entity_key.is_empty()
                || condition.entity_key.len() > 512
                || !revision_keys.insert(&condition.entity_key)
            {
                return Err(StorageError::Rejected(
                    "invalid compare-and-swap conditions".into(),
                ));
            }
        }
        for revision in initial_revisions {
            if !(1..=memoweave_domain::MAX_WIRE_INTEGER).contains(&revision.revision)
                || revision.entity_key.is_empty()
                || revision.entity_key.len() > 512
                || !revision_keys.insert(&revision.entity_key)
            {
                return Err(StorageError::Rejected("invalid restored revision".into()));
            }
        }
        let _waiter_guard = self.enter_write_priority(priority);
        let mut conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        guard()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = tx.query_row(
            "SELECT owner,input_hash,memory_seq,result_json FROM sto_commands WHERE command_key=?1",
            [&spec.idempotency_key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        );
        match previous {
            Ok((stored_owner, input, seq, result)) => {
                if stored_owner != owner || input != spec.input_hash {
                    return Err(StorageError::Conflict);
                }
                guard()?;
                return Ok(CommitReceipt {
                    memory_seq: seq as u64,
                    result: serde_json::from_str(&result)
                        .map_err(|_| StorageError::Rejected("corrupt command receipt".into()))?,
                    replayed: true,
                });
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => (),
            Err(e) => return Err(e.into()),
        }
        if let Some(expected) = expected_memory_seq {
            let current: i64 = tx.query_row(
                "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            if u64::try_from(current).ok() != Some(expected) {
                return Err(StorageError::Conflict);
            }
        }
        for condition in &spec.compare_and_swap {
            let current = tx.query_row(
                "SELECT revision FROM sto_revisions WHERE owner=?1 AND entity_key=?2",
                rusqlite::params![owner, condition.entity_key],
                |r| r.get::<_, i64>(0),
            );
            let current = match current {
                Ok(v) => v,
                Err(rusqlite::Error::QueryReturnedNoRows) => 0,
                Err(e) => return Err(e.into()),
            };
            if current < 0 || current as u64 != condition.expected_revision {
                return Err(StorageError::Conflict);
            }
        }
        for revision in initial_revisions {
            let exists = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sto_revisions WHERE owner=?1 AND entity_key=?2)",
                rusqlite::params![owner, revision.entity_key],
                |r| r.get::<_, bool>(0),
            )?;
            if exists {
                return Err(StorageError::Conflict);
            }
        }
        // Flush any substrate statements before installing the owner-scoped authorizer
        // and guarantee authorizer removal + cache flush on any exit path.
        tx.flush_prepared_statement_cache();
        let (result, emitted_events) = {
            tx.authorizer(Some(owner_authorizer(owner.into())))?;
            let _auth_guard = ScopedAuthorizerGuard(&tx);
            let context = TxContext {
                connection: &tx,
                events: RefCell::new(vec![]),
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| apply(&context)));
            let events = context.events.into_inner();
            (outcome, events)
        };
        let result = match result {
            Ok(result) => result?,
            Err(_) => return Err(StorageError::CommandPanicked),
        };
        failpoint("after_body");
        guard()?;
        let previous_seq = tx.query_row(
            "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0),
        )?;
        if previous_seq < 0 || previous_seq as u64 >= memoweave_domain::MAX_WIRE_INTEGER {
            return Err(StorageError::Rejected("commit sequence exhausted".into()));
        }
        tx.execute(
            "UPDATE sto_commit_state SET memory_seq=memory_seq+1 WHERE singleton=1",
            [],
        )?;
        let seq = tx.query_row(
            "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0),
        )?;
        for condition in &spec.compare_and_swap {
            tx.execute("INSERT INTO sto_revisions(owner,entity_key,revision) VALUES(?1,?2,?3) ON CONFLICT(owner,entity_key) DO UPDATE SET revision=excluded.revision",rusqlite::params![owner,condition.entity_key,condition.expected_revision as i64+1])?;
        }
        for revision in initial_revisions {
            tx.execute(
                "INSERT INTO sto_revisions(owner,entity_key,revision) VALUES(?1,?2,?3)",
                rusqlite::params![owner, revision.entity_key, revision.revision as i64],
            )?;
        }
        for (index, (topic, payload)) in emitted_events.into_iter().enumerate() {
            tx.execute("INSERT INTO sto_outbox(event_key,memory_seq,topic,payload_json) VALUES(?1,?2,?3,?4)",rusqlite::params![format!("{}:{index}",spec.idempotency_key),seq,topic,payload.to_string()])?;
        }
        tx.execute("INSERT INTO sto_commands(command_key,owner,input_hash,memory_seq,result_json,policy_epoch,deletion_epoch) VALUES(?1,?2,?3,?4,?5,?6,?7)",rusqlite::params![spec.idempotency_key,owner,spec.input_hash,seq,result.to_string(),spec.epochs.policy as i64,spec.epochs.deletion as i64])?;
        failpoint("before_commit");
        tx.commit()?;
        self.shared
            .committed_memory_seq
            .store(seq.max(0) as u64, Ordering::Release);
        match priority {
            WritePriority::Interactive => {
                self.shared
                    .telemetry
                    .interactive_commits
                    .fetch_add(1, Ordering::Relaxed);
            }
            WritePriority::Background => {
                self.shared
                    .telemetry
                    .background_commits
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        self.maybe_passive_checkpoint_locked(&conn);
        failpoint("after_commit");
        Ok(CommitReceipt {
            memory_seq: seq as u64,
            result,
            replayed: false,
        })
    }

    pub fn memory_seq(&self) -> Result<u64> {
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        Ok(conn.query_row(
            "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }
}
