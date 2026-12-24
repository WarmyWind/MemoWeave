//! Restrict first, persist the protected intent ledger, then apply the main database projection.
use crate::{ControlBook, Decision, Grant, PolicySnapshot, ScopeQuery, SourceState};
use chrono::{DateTime, Utc};
use memoweave_domain::{BootId, Epochs, MAX_WIRE_INTEGER, Validate};
use memoweave_storage::{
    CommandSpec, Migration, ModuleWriter, ProtectedDocument, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

pub fn migration() -> Migration {
    Migration {
        owner: "POL",
        version: 1,
        tables: &["pol_snapshot", "pol_source_controls"],
        sql: "CREATE TABLE pol_snapshot(singleton INTEGER PRIMARY KEY CHECK(singleton=1),snapshot_json TEXT NOT NULL); INSERT INTO pol_snapshot VALUES(1,'{\"epochs\":{\"policy\":1,\"deletion\":1},\"grants\":[]}'); CREATE TABLE pol_source_controls(source_id TEXT PRIMARY KEY,state_json TEXT NOT NULL);",
    }
}
pub fn journal_migration() -> Migration {
    Migration {
        owner: "POL",
        version: 2,
        tables: &["pol_journal_state"],
        sql: "CREATE TABLE pol_journal_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),generation INTEGER NOT NULL,checksum TEXT NOT NULL); INSERT INTO pol_journal_state VALUES(1,0,'');",
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("policy storage: {0}")]
    Storage(#[from] StorageError),
    #[error("policy data: {0}")]
    Data(#[from] serde_json::Error),
    #[error("policy version conflict")]
    Conflict,
    #[error("policy lock unavailable")]
    Unavailable,
    #[error("policy intent pending durable reconciliation")]
    Pending,
    #[error("invalid policy intent ledger")]
    InvalidLedger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyCacheStamp {
    pub service_boot: BootId,
    pub epochs: Epochs,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlJournalCheckpoint {
    pub epochs: Epochs,
    pub generation: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyInvalidation {
    pub stamp: PolicyCacheStamp,
    pub pending: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct JournalState {
    schema_version: u32,
    generation: u64,
    snapshot: PolicySnapshot,
    controls: BTreeMap<String, SourceState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    global_stop: Option<GlobalStopPreference>,
}

const RETIRED_JOURNAL_VERSION: u32 = 3;
const MAX_RETIREMENT_RECEIPT: usize = 4096;

#[derive(Deserialize)]
struct JournalVersion {
    schema_version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetiredJournal {
    schema_version: u32,
    previous: JournalState,
    receipt: Vec<u8>,
}

/// Read the authenticated retirement receipt without opening the policy writer
/// or exposing the sealed authorization history.
pub fn primary_retirement(document: &ProtectedDocument) -> Result<Option<Vec<u8>>, PolicyError> {
    let Some(bytes) = document.read()? else {
        return Ok(None);
    };
    let format: JournalVersion =
        serde_json::from_slice(&bytes).map_err(|_| PolicyError::InvalidLedger)?;
    match format.schema_version {
        1 | 2 => Ok(None),
        RETIRED_JOURNAL_VERSION => {
            let retired: RetiredJournal =
                serde_json::from_slice(&bytes).map_err(|_| PolicyError::InvalidLedger)?;
            if retired.receipt.is_empty() || retired.receipt.len() > MAX_RETIREMENT_RECEIPT {
                return Err(PolicyError::InvalidLedger);
            }
            Ok(Some(retired.receipt))
        }
        _ => Err(PolicyError::InvalidLedger),
    }
}

/// The composition root holds the exclusive source profile locks and has
/// already issued a receipt in memory for the checked policy checkpoint.
/// Earlier policy readers fail closed on this new terminal format.
pub fn seal_primary_retirement(
    document: &ProtectedDocument,
    previous_sha256: &str,
    receipt: &[u8],
) -> Result<(), PolicyError> {
    if receipt.is_empty() || receipt.len() > MAX_RETIREMENT_RECEIPT {
        return Err(PolicyError::InvalidLedger);
    }
    let bytes = document.read()?.ok_or(PolicyError::InvalidLedger)?;
    if format!("{:x}", Sha256::digest(&bytes)) != previous_sha256 {
        return Err(PolicyError::Conflict);
    }
    let previous: JournalState =
        serde_json::from_slice(&bytes).map_err(|_| PolicyError::InvalidLedger)?;
    if !matches!(previous.schema_version, 1 | 2) {
        return Err(PolicyError::InvalidLedger);
    }
    document.write(&serde_json::to_vec(&RetiredJournal {
        schema_version: RETIRED_JOURNAL_VERSION,
        previous,
        receipt: receipt.to_vec(),
    })?)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalStopPreference {
    pub version: u64,
    pub blocked: bool,
}

impl GlobalStopPreference {
    pub fn is_valid(self) -> bool {
        self.version < MAX_WIRE_INTEGER && (self.version > 0 || !self.blocked)
    }
}

pub struct PolicyService {
    writer: ModuleWriter,
    current: RwLock<Arc<PolicySnapshot>>,
    updates: Mutex<()>,
    document: ProtectedDocument,
    journal: Mutex<JournalState>,
    pending_target: Mutex<Option<PolicySnapshot>>,
    pending: AtomicBool,
    service_boot: BootId,
    cache_generation: AtomicU64,
    listeners: Mutex<Vec<mpsc::Sender<PolicyInvalidation>>>,
}

fn validate_snapshot(snapshot: &PolicySnapshot) -> Result<(), PolicyError> {
    snapshot
        .epochs
        .validate()
        .map_err(|_| PolicyError::InvalidLedger)?;
    let mut ids = BTreeSet::new();
    for grant in &snapshot.grants {
        if !ids.insert(grant.id) || grant.resources.iter().any(|r| r.id.is_empty()) {
            return Err(PolicyError::InvalidLedger);
        }
    }
    Ok(())
}

impl PolicyService {
    pub fn open(
        writer: ModuleWriter,
        reader: ReadView,
        document: ProtectedDocument,
    ) -> Result<Self, PolicyError> {
        let raw = reader.query(|c| {
            c.query_row(
                "SELECT snapshot_json FROM pol_snapshot WHERE singleton=1",
                [],
                |r| r.get::<_, String>(0),
            )
        })?;
        let database: PolicySnapshot = serde_json::from_str(&raw)?;
        validate_snapshot(&database)?;
        let database_generation = reader.query(|c| {
            c.query_row(
                "SELECT generation FROM pol_journal_state WHERE singleton=1",
                [],
                |r| r.get::<_, i64>(0),
            )
        })?;
        if database_generation < 0 {
            return Err(PolicyError::InvalidLedger);
        }
        let journal: JournalState = match document.read().map_err(|error| match error {
            StorageError::Authentication => PolicyError::InvalidLedger,
            error => error.into(),
        })? {
            Some(raw) => serde_json::from_slice(&raw).map_err(|_| PolicyError::InvalidLedger)?,
            None if database_generation == 0 => {
                let controls = reader.query(|c| {
                    c.query_map("SELECT state_json FROM pol_source_controls", [], |r| {
                        r.get::<_, String>(0)
                    })
                })?;
                let controls = controls
                    .iter()
                    .map(|s| serde_json::from_str::<SourceState>(s))
                    .collect::<Result<Vec<_>, _>>()?;
                let value = JournalState {
                    schema_version: 1,
                    generation: 1,
                    snapshot: database.clone(),
                    controls: controls
                        .into_iter()
                        .map(|s| (s.source_id.clone(), s))
                        .collect(),
                    global_stop: None,
                };
                document.write(&serde_json::to_vec(&value)?)?;
                value
            }
            None => return Err(PolicyError::InvalidLedger),
        };
        validate_snapshot(&journal.snapshot)?;
        let known_schema = match (journal.schema_version, journal.global_stop) {
            (1, None) => true,
            (2, Some(preference)) => preference.is_valid(),
            _ => false,
        };
        if !known_schema
            || journal.generation == 0
            || journal.generation > MAX_WIRE_INTEGER
            || journal.snapshot.epochs.policy < database.epochs.policy
            || journal.snapshot.epochs.deletion < database.epochs.deletion
        {
            return Err(PolicyError::InvalidLedger);
        }
        if journal.generation < database_generation as u64 {
            return Err(PolicyError::InvalidLedger);
        }
        let initial = PolicySnapshot {
            epochs: journal.snapshot.epochs.clone(),
            grants: vec![],
        };
        let service = Self {
            writer,
            current: RwLock::new(Arc::new(initial)),
            updates: Mutex::new(()),
            document,
            journal: Mutex::new(journal.clone()),
            pending_target: Mutex::new(None),
            pending: AtomicBool::new(true),
            service_boot: BootId::new(),
            cache_generation: AtomicU64::new(0),
            listeners: Mutex::new(vec![]),
        };
        service
            .sync_database(&journal)
            .map_err(|error| match error {
                PolicyError::Storage(StorageError::Conflict) => PolicyError::InvalidLedger,
                error => error,
            })?;
        service.publish(journal.snapshot, false)?;
        Ok(service)
    }
    pub fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
        Ok((**self.current.read().map_err(|_| PolicyError::Unavailable)?).clone())
    }

    /// Reauthenticate the independent journal. A database projection alone
    /// cannot attest the current policy and revocation state.
    pub fn control_journal_checkpoint(&self) -> Result<ControlJournalCheckpoint, PolicyError> {
        let _updates = self.updates.lock().map_err(|_| PolicyError::Unavailable)?;
        let journal = self.journal.lock().map_err(|_| PolicyError::Unavailable)?;
        if self.pending.load(Ordering::SeqCst) {
            return Err(PolicyError::Pending);
        }
        let bytes = self.document.read()?.ok_or(PolicyError::InvalidLedger)?;
        let mut expected = Sha256::new();
        serde_json::to_writer(&mut expected, &*journal)?;
        let digest = Sha256::digest(&bytes);
        if digest != expected.finalize() {
            return Err(PolicyError::InvalidLedger);
        }
        Ok(ControlJournalCheckpoint {
            epochs: journal.snapshot.epochs.clone(),
            generation: journal.generation,
            sha256: format!("{digest:x}"),
        })
    }
    pub fn cache_stamp(&self) -> Result<PolicyCacheStamp, PolicyError> {
        for _ in 0..4 {
            let generation = self.cache_generation.load(Ordering::SeqCst);
            if !generation.is_multiple_of(2) {
                continue;
            }
            let epochs = self
                .current
                .read()
                .map_err(|_| PolicyError::Unavailable)?
                .epochs
                .clone();
            if self.cache_generation.load(Ordering::SeqCst) == generation {
                return Ok(PolicyCacheStamp {
                    service_boot: self.service_boot,
                    epochs,
                    generation,
                });
            }
        }
        Err(PolicyError::Unavailable)
    }
    pub fn cache_is_current(&self, stamp: &PolicyCacheStamp) -> bool {
        self.cache_stamp().is_ok_and(|current| current == *stamp)
    }
    pub fn subscribe(&self) -> Result<mpsc::Receiver<PolicyInvalidation>, PolicyError> {
        let (sender, receiver) = mpsc::channel();
        self.listeners
            .lock()
            .map_err(|_| PolicyError::Unavailable)?
            .push(sender);
        Ok(receiver)
    }
    fn publish(&self, snapshot: PolicySnapshot, pending: bool) -> Result<(), PolicyError> {
        self.cache_generation.fetch_add(1, Ordering::SeqCst);
        *self.current.write().map_err(|_| PolicyError::Unavailable)? = Arc::new(snapshot);
        self.pending.store(pending, Ordering::SeqCst);
        self.cache_generation.fetch_add(1, Ordering::SeqCst);
        let event = PolicyInvalidation {
            stamp: self.cache_stamp()?,
            pending,
        };
        self.listeners
            .lock()
            .map_err(|_| PolicyError::Unavailable)?
            .retain(|s| s.send(event.clone()).is_ok());
        Ok(())
    }
    pub fn decide(&self, query: &ScopeQuery, now: DateTime<Utc>) -> Result<Decision, PolicyError> {
        self.evaluate(query, now, false)
    }
    /// Core revalidates retained sources; source/run/purpose restrictions are never replaced with global access.
    pub fn revalidate(
        &self,
        query: &ScopeQuery,
        now: DateTime<Utc>,
    ) -> Result<Decision, PolicyError> {
        self.evaluate(query, now, true)
    }
    /// Revalidate a small conjunction against one current immutable snapshot.
    /// Refreshes only epochs; resource, purpose, route and R1 identity remain
    /// caller restrictions, and the published restrictive snapshot still wins.
    pub fn revalidate_all(
        &self,
        queries: &[ScopeQuery],
        now: DateTime<Utc>,
    ) -> Result<Vec<Decision>, PolicyError> {
        if queries.is_empty() || queries.len() > 8 {
            return Err(PolicyError::Unavailable);
        }
        for _ in 0..4 {
            let generation = self.cache_generation.load(Ordering::SeqCst);
            if !generation.is_multiple_of(2) {
                std::thread::yield_now();
                continue;
            }
            let snapshot = self
                .current
                .read()
                .map_err(|_| PolicyError::Unavailable)?
                .clone();
            let decisions = queries
                .iter()
                .map(|q| {
                    let mut current = q.clone();
                    current.epochs = snapshot.epochs.clone();
                    snapshot.decide(&current, now)
                })
                .collect();
            if self.cache_generation.load(Ordering::SeqCst) == generation {
                return Ok(decisions);
            }
            std::thread::yield_now();
        }
        Err(PolicyError::Unavailable)
    }
    fn evaluate(
        &self,
        query: &ScopeQuery,
        now: DateTime<Utc>,
        refresh: bool,
    ) -> Result<Decision, PolicyError> {
        for _ in 0..4 {
            let generation = self.cache_generation.load(Ordering::SeqCst);
            if !generation.is_multiple_of(2) {
                continue;
            }
            let snapshot = self
                .current
                .read()
                .map_err(|_| PolicyError::Unavailable)?
                .clone();
            let mut current = query.clone();
            if refresh {
                current.epochs = snapshot.epochs.clone();
            }
            let result = snapshot.decide(&current, now);
            if self.cache_generation.load(Ordering::SeqCst) == generation {
                return Ok(result);
            }
        }
        Err(PolicyError::Unavailable)
    }
    fn update_journal(
        &self,
        update: impl FnOnce(&mut JournalState),
    ) -> Result<JournalState, PolicyError> {
        let mut stored = self.journal.lock().map_err(|_| PolicyError::Unavailable)?;
        self.append_journal(&mut stored, update)
    }

    fn append_journal(
        &self,
        stored: &mut JournalState,
        update: impl FnOnce(&mut JournalState),
    ) -> Result<JournalState, PolicyError> {
        if stored.generation >= MAX_WIRE_INTEGER {
            return Err(PolicyError::Conflict);
        }
        let mut next = stored.clone();
        update(&mut next);
        next.generation += 1;
        self.document.write(&serde_json::to_vec(&next)?)?;
        *stored = next.clone();
        Ok(next)
    }

    pub fn global_stop(&self) -> Result<Option<GlobalStopPreference>, PolicyError> {
        Ok(self
            .journal
            .lock()
            .map_err(|_| PolicyError::Unavailable)?
            .global_stop)
    }

    /// Persist an exact control version using the same protected intent and SQL projection as grants.
    pub fn persist_global_stop(&self, preference: GlobalStopPreference) -> Result<(), PolicyError> {
        if !preference.is_valid() {
            return Err(PolicyError::InvalidLedger);
        }
        let journal = {
            let mut stored = self.journal.lock().map_err(|_| PolicyError::Unavailable)?;
            match stored.global_stop {
                Some(current) if current == preference => stored.clone(),
                Some(current) if current.version >= preference.version => {
                    return Err(PolicyError::Conflict);
                }
                _ => self.append_journal(&mut stored, |next| {
                    next.schema_version = 2;
                    next.global_stop = Some(preference);
                })?,
            }
        };
        self.sync_latest(&journal)
    }
    fn sync_database(&self, journal: &JournalState) -> Result<(), PolicyError> {
        let raw = serde_json::to_string(journal)?;
        let hash = format!("{:x}", Sha256::digest(raw.as_bytes()));
        let spec = CommandSpec {
            idempotency_key: format!("policy-journal:{}", journal.generation),
            input_hash: hash.clone(),
            epochs: journal.snapshot.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||Ok(()),|tx| {
            let (generation,checksum)=tx.query_row("SELECT generation,checksum FROM pol_journal_state WHERE singleton=1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?;
            if generation>journal.generation as i64||(generation==journal.generation as i64&&checksum!=hash){return Err(StorageError::Conflict);}
            let stored=tx.query_row("SELECT snapshot_json FROM pol_snapshot WHERE singleton=1",[],|r|r.get::<_,String>(0))?;
            let stored:PolicySnapshot=serde_json::from_str(&stored).map_err(|_|StorageError::Rejected("corrupt policy state".into()))?;
            if stored.epochs.policy>journal.snapshot.epochs.policy||stored.epochs.deletion>journal.snapshot.epochs.deletion||(stored.epochs==journal.snapshot.epochs&&stored.grants!=journal.snapshot.grants){return Err(StorageError::Conflict);}
            if stored!=journal.snapshot {
                tx.execute("UPDATE pol_snapshot SET snapshot_json=?1 WHERE singleton=1",[serde_json::to_string(&journal.snapshot).map_err(|_|StorageError::Rejected("policy encoding".into()))?])?;
                tx.emit("policy.changed",serde_json::json!({"epochs":journal.snapshot.epochs}))?;
            }
            for state in journal.controls.values() {
                tx.execute("INSERT INTO pol_source_controls(source_id,state_json) VALUES(?1,?2) ON CONFLICT(source_id) DO UPDATE SET state_json=excluded.state_json",[state.source_id.clone(),serde_json::to_string(state).map_err(|_|StorageError::Rejected("control encoding".into()))?])?;
            }
            tx.execute("UPDATE pol_journal_state SET generation=?1,checksum=?2 WHERE singleton=1",[journal.generation.to_string(),hash.clone()])?;
            Ok(serde_json::json!({"generation":journal.generation}))
        })?;
        Ok(())
    }
    fn sync_latest(&self, initial: &JournalState) -> Result<(), PolicyError> {
        let mut current = initial.clone();
        for _ in 0..4 {
            match self.sync_database(&current) {
                Ok(()) => return Ok(()),
                Err(PolicyError::Storage(StorageError::Conflict)) => {
                    let latest = self
                        .journal
                        .lock()
                        .map_err(|_| PolicyError::Unavailable)?
                        .clone();
                    if latest.generation <= current.generation {
                        return Err(PolicyError::Conflict);
                    }
                    current = latest;
                }
                Err(error) => return Err(error),
            }
        }
        Err(PolicyError::Pending)
    }
    /// Root supplies the epoch read from its actual durable LIF coordinator.
    /// This invalidates old work without granting anything or rewriting source
    /// capture epochs. Never accept an arbitrary UI/model epoch here.
    pub fn adopt_deletion_epoch(&self, deletion: u64) -> Result<Epochs, PolicyError> {
        let _updates = self.updates.lock().map_err(|_| PolicyError::Unavailable)?;
        if self.pending.load(Ordering::SeqCst) {
            return Err(PolicyError::Pending);
        }
        let old = self.snapshot()?;
        if deletion < old.epochs.deletion || deletion == 0 || deletion > MAX_WIRE_INTEGER {
            return Err(PolicyError::Conflict);
        }
        if deletion == old.epochs.deletion {
            return Ok(old.epochs);
        }
        let mut intended = old;
        intended.epochs.deletion = deletion;
        validate_snapshot(&intended)?;
        *self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)? = Some(intended.clone());
        self.publish(
            PolicySnapshot {
                epochs: intended.epochs.clone(),
                grants: vec![],
            },
            true,
        )?;
        let journal = self.update_journal(|state| state.snapshot = intended.clone())?;
        self.sync_latest(&journal)?;
        self.publish(intended.clone(), false)?;
        *self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)? = None;
        Ok(intended.epochs)
    }
    pub fn replace_grants(
        &self,
        expected_policy: u64,
        grants: Vec<Grant>,
        _operation_key: &str,
    ) -> Result<Epochs, PolicyError> {
        let _updates = self.updates.lock().map_err(|_| PolicyError::Unavailable)?;
        if self.pending.load(Ordering::SeqCst) {
            return Err(PolicyError::Pending);
        }
        let old = self.snapshot()?;
        if old.epochs.policy != expected_policy || expected_policy >= MAX_WIRE_INTEGER {
            return Err(PolicyError::Conflict);
        }
        let epochs = Epochs {
            policy: expected_policy + 1,
            deletion: old.epochs.deletion,
        };
        let intended = PolicySnapshot {
            epochs: epochs.clone(),
            grants,
        };
        validate_snapshot(&intended)?;
        let unchanged = old
            .grants
            .iter()
            .filter(|previous| intended.grants.iter().any(|next| *previous == next))
            .cloned()
            .collect();
        *self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)? = Some(intended.clone());
        // Do not publish a new authority epoch until its intent is durable. A separate cache generation closes display gates immediately.
        self.publish(
            PolicySnapshot {
                epochs: old.epochs,
                grants: unchanged,
            },
            true,
        )?;
        let journal = self.update_journal(|state| state.snapshot = intended.clone())?;
        let mut restricted = self.snapshot()?;
        restricted.epochs = epochs.clone();
        self.publish(restricted, true)?;
        self.sync_latest(&journal)?;
        self.publish(intended, false)?;
        *self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)? = None;
        Ok(epochs)
    }
    pub fn recover_pending(&self) -> Result<(), PolicyError> {
        let _updates = self.updates.lock().map_err(|_| PolicyError::Unavailable)?;
        let target = self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)?
            .clone();
        let journal = if let Some(target) = target {
            self.update_journal(|state| state.snapshot = target)?
        } else {
            self.journal
                .lock()
                .map_err(|_| PolicyError::Unavailable)?
                .clone()
        };
        self.sync_latest(&journal)?;
        self.publish(journal.snapshot, false)?;
        *self
            .pending_target
            .lock()
            .map_err(|_| PolicyError::Unavailable)? = None;
        Ok(())
    }
    /// The returned intent is durable even if the database projection is temporarily unavailable.
    pub fn save_controls(
        &self,
        states: &[SourceState],
        _operation_key: &str,
    ) -> Result<bool, PolicyError> {
        let journal = self.update_journal(|journal| {
            for state in states {
                let newer = journal.controls.get(&state.source_id).is_none_or(|old| {
                    old.controller_boot != state.controller_boot
                        || old.control_version <= state.control_version
                });
                if newer {
                    journal
                        .controls
                        .insert(state.source_id.clone(), state.clone());
                }
            }
        })?;
        Ok(self.sync_database(&journal).is_ok())
    }
    pub fn restore_controls(&self) -> Result<ControlBook, PolicyError> {
        Ok(ControlBook::restore(
            self.journal
                .lock()
                .map_err(|_| PolicyError::Unavailable)?
                .controls
                .values()
                .cloned()
                .collect(),
        ))
    }
}
