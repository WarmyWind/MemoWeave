//! Absolute independent deadlines. Read gates never wait for a cleanup sweep.
//! Root registers metadata from actual providers; this module owns no bodies.
use crate::{CopyDisposition, CopyImpact, CopyKind, LifecycleError, ScopeInventory};
use memoweave_domain::*;
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
};
#[path = "text_cleanup_receipts.rs"]
mod text_cleanup_receipts;
pub use text_cleanup_receipts::{
    TextCleanupOwner, source_text_key, text_cleanup_receipts_migration,
    text_cleanup_schedule_migration,
};
#[path = "retention_history.rs"]
mod retention_history;
pub use retention_history::{
    RetentionOperationStatus, retention_devices_migration, retention_history_migration,
};

pub fn source_binary_key(source: &SourceRef) -> String {
    format!("ING.binary:{}", source.idempotency_key())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BackupRetention {
    keys: Vec<String>,
    pub(crate) until_ms: Option<i64>,
}

pub const DAY_MS: i64 = 86_400_000;
pub type RetentionClock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type RetentionGate = Arc<dyn Fn() -> bool + Send + Sync>;

pub fn retention_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 3,
        tables: &["lif_retention_policy", "lif_retention_entries"],
        sql: "CREATE TABLE lif_retention_policy(singleton INTEGER PRIMARY KEY CHECK(singleton=1),revision INTEGER NOT NULL,body_json TEXT NOT NULL); CREATE TABLE lif_retention_entries(entry_key TEXT PRIMARY KEY,body_json TEXT NOT NULL,deadline_ms INTEGER NOT NULL,cleaned INTEGER NOT NULL); CREATE INDEX lif_retention_due ON lif_retention_entries(cleaned,deadline_ms);",
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RetentionPolicy {
    pub revision: u64,
    pub audio_days: u32,
    pub work_days: u32,
    pub execution_days: u32,
    pub diagnostic_days: u32,
}
impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            revision: 1,
            audio_days: 7,
            work_days: 180,
            execution_days: 90,
            diagnostic_days: 30,
        }
    }
}
impl RetentionPolicy {
    fn validate(&self) -> Result<(), LifecycleError> {
        if self.revision == 0
            || self.revision > MAX_WIRE_INTEGER
            || [
                self.audio_days,
                self.work_days,
                self.execution_days,
                self.diagnostic_days,
            ]
            .iter()
            .any(|d| *d == 0 || *d > 3650)
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetentionClass {
    OriginalAudio,
    OrdinaryFrame,
    AuthorizedKeyframe,
    WorkText,
    WorkRecord,
    FixedOriginal,
    Execution,
    Diagnostic,
    AuthorizedVoiceFeature,
    VoiceSample,
    ScopedRule,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RetentionRegistration {
    pub key: String,
    pub owner: String,
    pub class: RetentionClass,
    /// Root supplies the actual capture/adoption anchor, never a date parsed
    /// from document prose. Late-import occurrence time remains separate.
    pub anchor_ms: i64,
    /// Mandatory for keyframes, fixed originals, samples, features and rules.
    /// A finite permission deadline, not model importance or an infinite pin.
    pub explicit_until_ms: Option<i64>,
    pub sources: Vec<SourceRef>,
    pub derived_keys: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RetentionEntry {
    pub registration: RetentionRegistration,
    pub deadline_ms: i64,
    pub cleaned: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RetentionImpact {
    pub entries: Vec<RetentionEntry>,
    pub exclusive_sources: Vec<SourceRef>,
    pub shared_sources: Vec<SourceRef>,
    pub derived_keys: Vec<String>,
    pub copies: Vec<CopyImpact>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RetentionPreview {
    pub operation: RunId,
    pub expected_policy: RetentionPolicy,
    pub next_policy: RetentionPolicy,
    pub catalog_sha256: String,
    pub inventory_revision: u64,
    pub epochs: Epochs,
    pub evaluated_ms: i64,
    pub impact: RetentionImpact,
}
/// The executable token cannot be reconstructed from JSON/UI/model output.
pub struct PreparedRetention {
    preview: RetentionPreview,
    inventory_sha256: String,
    phone_devices: Option<Vec<RetentionDevice>>,
}
impl PreparedRetention {
    pub fn preview(&self) -> &RetentionPreview {
        &self.preview
    }
    pub fn phone_devices(&self) -> Option<&[RetentionDevice]> {
        self.phone_devices.as_deref()
    }
}

/// A paired identity and its trust generation at the time of confirmation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionDevice {
    pub device: DeviceId,
    pub trust_generation: u64,
}
#[derive(Default)]
struct Catalog {
    policy: RetentionPolicy,
    entries: BTreeMap<String, RetentionEntry>,
    pending: Option<String>,
}

fn backup_deadline<'a>(
    state: &Catalog,
    mut keys: impl Iterator<Item = &'a String>,
    recorded_until: Option<i64>,
) -> Result<Option<i64>, LifecycleError> {
    keys.try_fold(recorded_until, |until, key| {
        let entry = state.entries.get(key).ok_or(LifecycleError::Stale)?;
        let deadline = if entry.cleaned { 0 } else { entry.deadline_ms };
        Ok(Some(until.map_or(deadline, |old| old.min(deadline))))
    })
}

pub struct RetentionStore {
    writer: ModuleWriter,
    reader: ReadView,
    clock: RetentionClock,
    gate: RetentionGate,
    policy_change_gate: RetentionGate,
    now_floor: AtomicI64,
    state: RwLock<Catalog>,
    serial: Mutex<()>,
}
fn fail(_: impl std::fmt::Display) -> LifecycleError {
    LifecycleError::Persistence
}
fn digest(value: &impl Serialize) -> Result<String, LifecycleError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(fail)?)
    ))
}
fn safe_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'.' | b'_' | b'-'))
}
fn business(class: &RetentionClass) -> bool {
    matches!(class, RetentionClass::WorkText | RetentionClass::WorkRecord)
}
fn deadline(reg: &RetentionRegistration, policy: &RetentionPolicy) -> Result<i64, LifecycleError> {
    if !safe_key(&reg.key)
        || reg.owner.len() != 3
        || !reg.owner.bytes().all(|b| b.is_ascii_uppercase())
        || reg.anchor_ms < 0
        || reg.sources.is_empty()
        || reg.sources.len() > 128
        || reg.sources.iter().any(|s| s.validate().is_err())
        || reg
            .sources
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>()
            .len()
            != reg.sources.len()
        || reg.derived_keys.len() > 4096
        || reg.derived_keys.iter().any(|k| !safe_key(k))
    {
        return Err(LifecycleError::Invalid);
    }
    let days = match reg.class {
        RetentionClass::OriginalAudio => Some(policy.audio_days),
        RetentionClass::WorkText | RetentionClass::WorkRecord => Some(policy.work_days),
        RetentionClass::Execution => Some(policy.execution_days),
        RetentionClass::Diagnostic => Some(policy.diagnostic_days),
        _ => None,
    };
    let default = if reg.class == RetentionClass::OrdinaryFrame {
        reg.anchor_ms.checked_add(300_000)
    } else {
        days.and_then(|d| reg.anchor_ms.checked_add(i64::from(d) * DAY_MS))
    };
    let result = match (reg.explicit_until_ms, default) {
        (Some(until), Some(limit)) if reg.class == RetentionClass::OrdinaryFrame => {
            until.min(limit)
        }
        (Some(until), _) => until,
        (None, Some(limit)) => limit,
        _ => return Err(LifecycleError::NotAuthorized),
    };
    if result <= reg.anchor_ms || result > 253_402_300_799_999 {
        return Err(LifecycleError::Invalid);
    }
    Ok(result)
}

fn recovery_deadline(
    entry: &RetentionEntry,
    policy: &RetentionPolicy,
) -> Result<i64, LifecycleError> {
    let mut registration = entry.registration.clone();
    if matches!(
        registration.class,
        RetentionClass::OriginalAudio | RetentionClass::WorkText | RetentionClass::WorkRecord
    ) {
        registration.explicit_until_ms = None;
    }
    Ok(entry.deadline_ms.min(deadline(&registration, policy)?))
}

impl RetentionStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        clock: RetentionClock,
        gate: RetentionGate,
    ) -> Result<Self, LifecycleError> {
        let policies = reader
            .query(|c| {
                c.query_map("SELECT body_json FROM lif_retention_policy", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(fail)?;
        let policy: RetentionPolicy = policies
            .first()
            .map(|p| serde_json::from_str(p).map_err(fail))
            .transpose()?
            .unwrap_or_default();
        policy.validate()?;
        let mut entries = BTreeMap::new();
        for raw in reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json,deadline_ms,cleaned FROM lif_retention_entries",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, bool>(2)?,
                        ))
                    },
                )
            })
            .map_err(fail)?
        {
            let registration: RetentionRegistration = serde_json::from_str(&raw.0).map_err(fail)?;
            deadline(&registration, &policy)?;
            entries.insert(
                registration.key.clone(),
                RetentionEntry {
                    registration,
                    deadline_ms: raw.1,
                    cleaned: raw.2,
                },
            );
        }
        Ok(Self {
            writer,
            reader,
            clock,
            policy_change_gate: gate.clone(),
            gate,
            now_floor: AtomicI64::new(0),
            state: RwLock::new(Catalog {
                policy,
                entries,
                pending: None,
            }),
            serial: Mutex::new(()),
        })
    }
    /// Trusted hosts may admit user-confirmed restrictions independently of
    /// creating new work records. Apply still requires the live operation gate.
    pub fn with_policy_change_gate(mut self, gate: RetentionGate) -> Self {
        self.policy_change_gate = gate;
        self
    }
    fn now(&self) -> i64 {
        let now = (self.clock)();
        self.now_floor.fetch_max(now, Ordering::SeqCst).max(now)
    }
    pub fn policy(&self) -> Result<RetentionPolicy, LifecycleError> {
        Ok(self.state.read().map_err(fail)?.policy.clone())
    }
    /// Directly update retention policy day counts (1..=3650) and persist atomically.
    pub fn set_policy_days(
        &self,
        audio_days: Option<u32>,
        work_days: Option<u32>,
        execution_days: Option<u32>,
        diagnostic_days: Option<u32>,
        epochs: Epochs,
    ) -> Result<RetentionPolicy, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        epochs.validate().map_err(|_| LifecycleError::Invalid)?;
        if !(self.gate)() {
            return Err(LifecycleError::NotAuthorized);
        }
        let current = {
            let state = self.state.read().map_err(fail)?;
            if state.pending.is_some() {
                return Err(LifecycleError::Stale);
            }
            state.policy.clone()
        };
        let next = RetentionPolicy {
            revision: current
                .revision
                .checked_add(1)
                .ok_or(LifecycleError::Invalid)?,
            audio_days: audio_days.unwrap_or(current.audio_days),
            work_days: work_days.unwrap_or(current.work_days),
            execution_days: execution_days.unwrap_or(current.execution_days),
            diagnostic_days: diagnostic_days.unwrap_or(current.diagnostic_days),
        };
        next.validate()?;
        let body = serde_json::to_string(&next).map_err(|_| LifecycleError::Invalid)?;
        let hash = digest(&next)?;
        let spec = CommandSpec {
            idempotency_key: format!("lif:retention:policy-days:{}:{}", next.revision, hash),
            input_hash: hash,
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || {
                    if (self.gate)() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("retention-revoked".into()))
                    }
                },
                |tx| {
                    let stored = tx.query_map(
                        "SELECT revision, body_json FROM lif_retention_policy WHERE singleton=1",
                        [],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    )?;
                    if let Some((stored_rev, raw)) = stored.first() {
                        let stored_policy: RetentionPolicy =
                            serde_json::from_str(raw).map_err(|_| StorageError::Conflict)?;
                        if *stored_rev != current.revision as i64 || stored_policy != current {
                            return Err(StorageError::Conflict);
                        }
                        let updated = tx.execute(
                            "UPDATE lif_retention_policy SET revision=?1, body_json=?2 \
                             WHERE singleton=1 AND revision=?3",
                            rusqlite::params![next.revision as i64, body, current.revision as i64],
                        )?;
                        if updated != 1 {
                            return Err(StorageError::Conflict);
                        }
                    } else {
                        if current != RetentionPolicy::default() {
                            return Err(StorageError::Conflict);
                        }
                        tx.execute(
                            "INSERT INTO lif_retention_policy(singleton,revision,body_json) VALUES(1,?1,?2)",
                            rusqlite::params![next.revision as i64, body],
                        )?;
                    }
                    Ok(json!({"revision": next.revision}))
                },
            )
            .map_err(|e| match e {
                StorageError::Conflict => LifecycleError::Stale,
                StorageError::Rejected(_) => LifecycleError::NotAuthorized,
                other => fail(other),
            })?;
        let mut state = self.state.write().map_err(fail)?;
        state.policy = next.clone();
        Ok(next)
    }
    /// A failed or in-flight restriction closes reads until the policy commits.
    pub fn readable_policy_revision(&self) -> Result<u64, LifecycleError> {
        let state = self.state.read().map_err(fail)?;
        if state.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        Ok(state.policy.revision)
    }
    pub fn next_deadline(&self, keys: &[String]) -> Result<Option<i64>, LifecycleError> {
        let now = self.now();
        let state = self.state.read().map_err(fail)?;
        if state.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        Ok(keys
            .iter()
            .filter_map(|key| state.entries.get(key))
            .filter(|entry| !entry.cleaned && entry.deadline_ms > now)
            .map(|entry| entry.deadline_ms)
            .min())
    }
    pub fn before_deadline(&self, deadline: Option<i64>) -> bool {
        deadline.is_none_or(|deadline| self.now() < deadline)
    }

    /// The committed source deadline travels separately from the portable data.
    pub fn recovery_entry(&self, key: &str) -> Result<Option<RetentionEntry>, LifecycleError> {
        let state = self.state.read().map_err(fail)?;
        if state.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        Ok(state.entries.get(key).filter(|entry| !entry.cleaned).cloned())
    }

    /// Apply the tighter of the source's absolute deadline and this profile's
    /// current policy to the original capture/adoption anchor.
    pub fn allows_recovery(&self, entry: &RetentionEntry) -> bool {
        let now = self.now();
        self.state.read().is_ok_and(|state| {
            if entry.cleaned || entry.deadline_ms <= now || state.pending.is_some() {
                return false;
            }
            recovery_deadline(entry, &state.policy).is_ok_and(|until| now < until)
        })
    }

    pub(crate) fn backup_retention(
        &self,
        sources: &[SourceRef],
        originals: &[SourceRef],
        archived_at_ms: i64,
    ) -> Result<BackupRetention, LifecycleError> {
        let state = self.state.read().map_err(fail)?;
        if state.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        // Export already removed text that was unavailable when archived.
        // Only the binary sources actually present in the archive are bound.
        let keys = sources
            .iter()
            .map(source_text_key)
            .filter(|key| {
                state
                    .entries
                    .get(key)
                    .is_some_and(|entry| entry.deadline_ms > archived_at_ms)
            })
            .chain(originals.iter().map(source_binary_key))
            .collect::<BTreeSet<_>>();
        let until_ms = backup_deadline(&state, keys.iter(), None)?;
        Ok(BackupRetention {
            keys: keys.into_iter().collect(),
            until_ms,
        })
    }

    pub(crate) fn current_backup_deadline(
        &self,
        retention: &BackupRetention,
    ) -> Result<Option<i64>, LifecycleError> {
        let state = self.state.read().map_err(fail)?;
        if state.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        backup_deadline(&state, retention.keys.iter(), retention.until_ms)
    }

    /// Missing metadata is never permission to retain/read a managed object.
    pub fn allows(&self, key: &str) -> bool {
        let now = self.now();
        self.state.read().is_ok_and(|s| {
            s.entries
                .get(key)
                .is_some_and(|e| !e.cleaned && e.deadline_ms > now)
        })
    }
    pub fn register(
        &self,
        reg: RetentionRegistration,
        epochs: Epochs,
    ) -> Result<RetentionEntry, LifecycleError> {
        self.register_batch(vec![reg], epochs)?
            .into_iter()
            .next()
            .ok_or(LifecycleError::Invalid)
    }
    /// Bounded bulk adoption avoids fsync per catalog record. Replays cannot
    /// renew the deadline of an existing key.
    pub fn register_batch(
        &self,
        registrations: Vec<RetentionRegistration>,
        epochs: Epochs,
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        self.register_with_caps(registrations, &BTreeMap::new(), epochs, || true)
    }

    /// Preserve the original anchor and the earlier of the two profiles'
    /// deadlines. Used only for evidence admitted into the receiving shadow.
    pub fn restore_batch(
        &self,
        entries: Vec<RetentionEntry>,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        let now = self.now();
        if entries.iter().any(|entry| {
            entry.cleaned || entry.deadline_ms <= now.max(entry.registration.anchor_ms)
        }) {
            return Err(LifecycleError::Stale);
        }
        let mut caps = BTreeMap::new();
        let registrations = entries.into_iter().map(|entry| {
            caps.insert(entry.registration.key.clone(), entry.deadline_ms);
            entry.registration
        }).collect();
        self.register_with_caps(registrations, &caps, epochs, live)
    }

    fn register_with_caps(
        &self,
        registrations: Vec<RetentionRegistration>,
        caps: &BTreeMap<String, i64>,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        epochs.validate().map_err(fail)?;
        if !(self.gate)() || !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        if registrations.is_empty() || registrations.len() > 1000 {
            return Err(LifecycleError::Invalid);
        }
        let mut seen = BTreeSet::new();
        let mut fresh = vec![];
        let mut result = vec![];
        let policy = {
            let state = self.state.read().map_err(fail)?;
            if state.pending.is_some() || state.entries.len() + registrations.len() > 1_000_000 {
                return Err(LifecycleError::Stale);
            }
            for reg in &registrations {
                if !seen.insert(&reg.key) {
                    return Err(LifecycleError::Invalid);
                }
                if let Some(old) = state.entries.get(&reg.key) {
                    if old.registration != *reg
                        || caps.get(&reg.key).is_some_and(|cap| *cap < old.deadline_ms || old.cleaned)
                    {
                        return Err(LifecycleError::Stale);
                    }
                    result.push(old.clone());
                    continue;
                }
                let mut entry = RetentionEntry {
                    registration: reg.clone(),
                    deadline_ms: deadline(reg, &state.policy)?,
                    cleaned: false,
                };
                if let Some(cap) = caps.get(&reg.key) {
                    entry.deadline_ms = *cap;
                    entry.deadline_ms = recovery_deadline(&entry, &state.policy)?;
                    if entry.deadline_ms <= self.now() {
                        return Err(LifecycleError::Stale);
                    }
                }
                fresh.push(entry.clone());
                result.push(entry);
            }
            state.policy.clone()
        };
        if fresh.is_empty() {
            return Ok(result);
        }
        let hash = if caps.is_empty() {
            digest(&registrations)?
        } else {
            digest(&(&registrations, caps))?
        };
        let spec = CommandSpec {
            idempotency_key: format!("lif:retention:batch:{hash}"),
            input_hash: hash,
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || {
                    if (self.gate)() && live()
                        && (caps.is_empty() || fresh.iter().all(|entry| entry.deadline_ms > self.now()))
                    {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("retention-revoked".into()))
                    }
                },
                |tx| {
                    let stored =
                        tx.query_map("SELECT body_json FROM lif_retention_policy", [], |r| {
                            r.get::<_, String>(0)
                        })?;
                    let current: RetentionPolicy = stored
                        .first()
                        .map(|s| serde_json::from_str(s))
                        .transpose()
                        .map_err(|_| StorageError::Conflict)?
                        .unwrap_or_default();
                    if current != policy {
                        return Err(StorageError::Conflict);
                    }
                    for entry in &fresh {
                        let body = serde_json::to_string(&entry.registration)
                            .map_err(|_| StorageError::Conflict)?;
                        tx.execute(
                            "INSERT INTO lif_retention_entries VALUES(?1,?2,?3,0)",
                            rusqlite::params![entry.registration.key, body, entry.deadline_ms],
                        )?;
                    }
                    Ok(json!(true))
                },
            )
            .map_err(fail)?;
        let mut state = self.state.write().map_err(fail)?;
        for entry in fresh {
            state.entries.insert(entry.registration.key.clone(), entry);
        }
        Ok(result)
    }
    fn impact(
        entries: &BTreeMap<String, RetentionEntry>,
        selected: Vec<RetentionEntry>,
        inventory: &ScopeInventory,
    ) -> RetentionImpact {
        let keys = selected
            .iter()
            .map(|e| e.registration.key.as_str())
            .collect::<BTreeSet<_>>();
        let affected = selected
            .iter()
            .flat_map(|e| e.registration.sources.iter().cloned())
            .map(|s| (s.idempotency_key(), s))
            .collect::<BTreeMap<_, _>>();
        let surviving = entries
            .values()
            .filter(|e| {
                !e.cleaned
                    && business(&e.registration.class)
                    && !keys.contains(e.registration.key.as_str())
            })
            .flat_map(|e| {
                e.registration
                    .sources
                    .iter()
                    .map(SourceRef::idempotency_key)
            })
            .collect::<BTreeSet<_>>();
        let mut exclusive_sources = vec![];
        let mut shared_sources = vec![];
        for (key, source) in &affected {
            if surviving.contains(key) {
                shared_sources.push(source.clone())
            } else {
                exclusive_sources.push(source.clone())
            }
        }
        let derived_keys = selected
            .iter()
            .flat_map(|e| e.registration.derived_keys.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let copies = copy_impacts(inventory, |s| affected.contains_key(&s.idempotency_key()));
        RetentionImpact {
            entries: selected,
            exclusive_sources,
            shared_sources,
            derived_keys,
            copies,
        }
    }
    /// Only a finite business shortening is supported here. Explicitly
    /// extended projects keep their separately approved deadline.
    pub fn preview_shorten(
        &self,
        operation: RunId,
        work_days: u32,
        inventory: &ScopeInventory,
    ) -> Result<PreparedRetention, LifecycleError> {
        self.prepare_shorten(operation, work_days, inventory, None)
    }

    pub fn preview_shorten_with_devices(
        &self,
        operation: RunId,
        work_days: u32,
        inventory: &ScopeInventory,
        mut devices: Vec<RetentionDevice>,
    ) -> Result<PreparedRetention, LifecycleError> {
        devices.sort();
        if devices.windows(2).any(|pair| pair[0].device == pair[1].device)
            || devices.iter().any(|device| !(1..=MAX_WIRE_INTEGER).contains(&device.trust_generation))
        {
            return Err(LifecycleError::Invalid);
        }
        self.prepare_shorten(operation, work_days, inventory, Some(devices))
    }

    fn prepare_shorten(
        &self,
        operation: RunId,
        work_days: u32,
        inventory: &ScopeInventory,
        phone_devices: Option<Vec<RetentionDevice>>,
    ) -> Result<PreparedRetention, LifecycleError> {
        let s = self.state.read().map_err(fail)?;
        if s.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        if work_days == 0
            || work_days >= s.policy.work_days
            || inventory.revision == 0
            || inventory.epochs.validate().is_err()
        {
            return Err(LifecycleError::Invalid);
        }
        let mut next = s.policy.clone();
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or(LifecycleError::Invalid)?;
        next.work_days = work_days;
        next.validate()?;
        let now = self.now();
        let mut selected = vec![];
        for e in s.entries.values().filter(|e| {
            business(&e.registration.class)
                && !e.cleaned
                && e.registration.explicit_until_ms.is_none()
        }) {
            let mut updated = e.clone();
            updated.deadline_ms = updated.deadline_ms.min(deadline(&e.registration, &next)?);
            if updated.deadline_ms <= now {
                selected.push(updated)
            }
        }
        let available = inventory
            .sources
            .iter()
            .map(|s| s.source.idempotency_key())
            .collect::<BTreeSet<_>>();
        if selected
            .iter()
            .flat_map(|e| &e.registration.sources)
            .any(|source| !available.contains(&source.idempotency_key()))
        {
            return Err(LifecycleError::Stale);
        }
        if selected.len() > 10000 {
            return Err(LifecycleError::Unsupported);
        }
        if let Some(first) = inventory.sources.first() {
            inventory.preview(
                operation,
                crate::LifecycleSelector::OneSource {
                    source: first.source.clone(),
                },
            )?;
        }
        Ok(PreparedRetention {
            preview: RetentionPreview {
                operation,
                expected_policy: s.policy.clone(),
                next_policy: next,
                catalog_sha256: digest(&s.entries)?,
                inventory_revision: inventory.revision,
                epochs: inventory.epochs.clone(),
                evaluated_ms: now,
                impact: Self::impact(&s.entries, selected, inventory),
            },
            inventory_sha256: digest(inventory)?,
            phone_devices,
        })
    }
    pub fn apply_shorten(
        &self,
        prepared: &PreparedRetention,
        inventory: &ScopeInventory,
        live: &dyn Fn() -> bool,
    ) -> Result<RetentionImpact, LifecycleError> {
        self.apply_shorten_with_related_sources(prepared, inventory, &[], live)
    }

    /// The caller may include sources with provider-verified parsed dependencies
    /// for copy accounting. This grants no authority to erase those sources.
    pub fn apply_shorten_with_related_sources(
        &self,
        prepared: &PreparedRetention,
        inventory: &ScopeInventory,
        related_sources: &[SourceRef],
        live: &dyn Fn() -> bool,
    ) -> Result<RetentionImpact, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        let p = &prepared.preview;
        if !(self.policy_change_gate)() || !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        if digest(inventory)? != prepared.inventory_sha256 {
            return Err(LifecycleError::Stale);
        }
        let recorded = retention_history::ConfirmedScope::new(
            p, inventory, related_sources, prepared.phone_devices(),
        );
        let prepared_hash = digest(&(p, &recorded))?;
        let mut next = {
            let s = self.state.read().map_err(fail)?;
            if s.policy != p.expected_policy
                || (digest(&s.entries)? != p.catalog_sha256
                    && s.pending.as_ref() != Some(&prepared_hash))
                || s.pending
                    .as_ref()
                    .is_some_and(|hash| hash != &prepared_hash)
            {
                return Err(LifecycleError::Stale);
            }
            s.entries.clone()
        };
        for e in next.values_mut().filter(|e| {
            business(&e.registration.class)
                && !e.cleaned
                && e.registration.explicit_until_ms.is_none()
        }) {
            e.deadline_ms = e
                .deadline_ms
                .min(deadline(&e.registration, &p.next_policy)?)
        }
        let spec = CommandSpec {
            idempotency_key: format!("lif:retention:policy:{}", p.operation),
            input_hash: prepared_hash.clone(),
            epochs: p.epochs.clone(),
            compare_and_swap: vec![],
        };
        let policy = serde_json::to_string(&p.next_policy).map_err(fail)?;
        // Deny first in this process. A failed commit retains the restrictive
        // deadlines and can be retried from the same prepared value.
        {
            let mut s = self.state.write().map_err(fail)?;
            s.entries = next.clone();
            s.pending = Some(prepared_hash);
        }
        self.writer
            .command(
                &spec,
                || {
                    if (self.policy_change_gate)() && live() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("retention-revoked".into()))
                    }
                },
                |tx| {
                    let policies = tx.query_map("SELECT body_json FROM lif_retention_policy", [], |r| {
                        r.get::<_, String>(0)
                    })?;
                    let stored_policy: RetentionPolicy = policies.first()
                        .map(|raw| serde_json::from_str(raw))
                        .transpose()
                        .map_err(|_| StorageError::Conflict)?
                        .unwrap_or_default();
                    let mut stored_entries = BTreeMap::new();
                    for (raw, deadline_ms, cleaned) in tx.query_map(
                        "SELECT body_json,deadline_ms,cleaned FROM lif_retention_entries", [],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?)),
                    )? {
                        let registration: RetentionRegistration = serde_json::from_str(&raw)
                            .map_err(|_| StorageError::Conflict)?;
                        stored_entries.insert(registration.key.clone(), RetentionEntry {
                            registration, deadline_ms, cleaned,
                        });
                    }
                    if stored_policy != p.expected_policy
                        || digest(&stored_entries).map_err(|_| StorageError::Conflict)? != p.catalog_sha256
                    {
                        return Err(StorageError::Conflict);
                    }
                    tx.execute(
                        "INSERT INTO lif_retention_policy VALUES(1,?1,?2)
                         ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,body_json=excluded.body_json",
                        rusqlite::params![p.next_policy.revision as i64, policy],
                    )?;
                    for entry in next.values() {
                        tx.execute(
                            "UPDATE lif_retention_entries SET deadline_ms=?1 WHERE entry_key=?2",
                            rusqlite::params![entry.deadline_ms, entry.registration.key],
                        )?;
                    }
                    recorded.store(tx, p)?;
                    tx.emit("retention.policy.shortened", json!({
                        "revision": p.next_policy.revision, "affected": p.impact.entries.len(),
                    }))?;
                    Ok(json!(true))
                },
            )
            .map_err(|e| if matches!(e, StorageError::Conflict) { LifecycleError::Stale } else { fail(e) })?;
        {
            let mut s = self.state.write().map_err(fail)?;
            s.policy = p.next_policy.clone();
            s.pending = None;
        }
        // Time may advance between preview and apply. Return all actually due
        // objects, never silently omit newly expired records.
        let now = self.now();
        let due = next
            .values()
            .filter(|e| business(&e.registration.class) && !e.cleaned && e.deadline_ms <= now)
            .cloned()
            .collect();
        Ok(Self::impact(&next, due, inventory))
    }
    pub fn due(&self, limit: usize) -> Result<Vec<RetentionEntry>, LifecycleError> {
        if limit == 0 || limit > 10000 {
            return Err(LifecycleError::Invalid);
        }
        let now = self.now();
        Ok(self
            .state
            .read()
            .map_err(fail)?
            .entries
            .values()
            .filter(|e| !e.cleaned && e.deadline_ms <= now)
            .take(limit)
            .cloned()
            .collect())
    }
    /// Exact persisted registration and deadline, for a trusted provider's
    /// live cleanup gate. Missing metadata alone is never delete authority.
    pub fn is_due(&self, expected: &RetentionEntry) -> bool {
        let now = self.now();
        self.state.read().is_ok_and(|catalog| {
            catalog.pending.is_none()
                && catalog
                    .entries
                    .get(&expected.registration.key)
                    .is_some_and(|entry| {
                        entry == expected && !entry.cleaned && entry.deadline_ms <= now
                    })
        })
    }
    /// Read a bounded page of the ING-owned text registrations. Other
    /// retention classes have separate cleanup owners and deadlines.
    pub fn due_source_text_page(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RetentionEntry>, LifecycleError> {
        use std::ops::Bound::{Excluded, Unbounded};
        if !(1..=256).contains(&limit) || after.is_some_and(|key| !safe_key(key)) {
            return Err(LifecycleError::Invalid);
        }
        let now = self.now();
        let catalog = self.state.read().map_err(fail)?;
        if catalog.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        Ok(catalog
            .entries
            .range::<str, _>((after.map_or(Unbounded, Excluded), Unbounded))
            .map(|(_, entry)| entry)
            .filter(|entry| {
                !entry.cleaned
                    && entry.deadline_ms <= now
                    && entry.registration.owner == "ING"
                    && entry.registration.class == RetentionClass::WorkText
            })
            .take(limit)
            .cloned()
            .collect())
    }
    /// Root calls only after the owning provider returned a verified complete
    /// receipt. This mark is not a substitute for physical cleanup.
    pub fn acknowledge_cleaned(
        &self,
        key: &str,
        epochs: Epochs,
        provider_verified: &dyn Fn() -> bool,
    ) -> Result<(), LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        if self.state.read().map_err(fail)?.pending.is_some() {
            return Err(LifecycleError::Stale);
        }
        let mut entry = self
            .state
            .read()
            .map_err(fail)?
            .entries
            .get(key)
            .cloned()
            .ok_or(LifecycleError::Invalid)?;
        if entry.deadline_ms > self.now() || !provider_verified() {
            return Err(LifecycleError::NotAuthorized);
        }
        if entry.cleaned {
            return Ok(());
        }
        let spec = CommandSpec {
            idempotency_key: format!("lif:retention:cleaned:{key}"),
            input_hash: digest(&entry)?,
            epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || {
                    if provider_verified() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("cleanup-unverified".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "UPDATE lif_retention_entries SET cleaned=1 WHERE entry_key=?1",
                        [key],
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(fail)?;
        entry.cleaned = true;
        self.state
            .write()
            .map_err(fail)?
            .entries
            .insert(key.into(), entry);
        Ok(())
    }
}

fn copy_impacts(
    inventory: &ScopeInventory,
    affected: impl Fn(&SourceRef) -> bool,
) -> Vec<CopyImpact> {
    inventory
        .copies
        .iter()
        .filter(|copy| copy.sources.iter().any(&affected))
        .map(|copy| CopyImpact {
            copy_id: copy.id,
            disposition: match copy.kind {
                CopyKind::PrimaryManaged => CopyDisposition::PendingLocalCleanup,
                CopyKind::PairedDevice { .. } => CopyDisposition::PendingDeviceAcknowledgement,
                CopyKind::ManagedBackup => CopyDisposition::PendingBackupRewriteOrInvalidation,
                CopyKind::IndependentExport => CopyDisposition::OutsideManagedBoundary,
            },
        })
        .collect()
}

#[cfg(test)]
mod set_policy_days_tests {
    use super::*;
    use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
    use std::sync::Barrier;

    fn open_store(path: &std::path::Path) -> (Storage, Arc<RetentionStore>) {
        let mut reg = MigrationRegistry::default();
        for m in crate::migrations() {
            reg.register(m).unwrap();
        }
        let db = Storage::open(path, DatabaseKey::from_bytes([41; 32]), &reg).unwrap();
        let store = Arc::new(
            RetentionStore::new(
                db.module_writer("LIF").unwrap(),
                db.read_view(),
                Arc::new(|| 1_700_000_000_000),
                Arc::new(|| true),
            )
            .unwrap(),
        );
        (db, store)
    }

    #[test]
    fn concurrent_set_policy_days_serializes_cleanly_and_persists_monotonic_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("main.db");
        let (db, store) = open_store(&db_path);
        let epochs = Epochs {
            policy: 1,
            deletion: 1,
        };
        let threads = 8usize;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::new();
        for i in 0..threads {
            let store = store.clone();
            let barrier = barrier.clone();
            let ep = epochs.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let days = 30 + (i as u32) * 10;
                store.set_policy_days(Some(days), None, None, None, ep)
            }));
        }
        let mut revisions = Vec::new();
        for h in handles {
            let pol = h.join().unwrap().expect("concurrent set_policy_days must succeed");
            revisions.push(pol.revision);
        }
        revisions.sort();
        // Starting from default revision 1, 8 serialized updates produce revisions 2..=9.
        assert_eq!(revisions, (2..=(1 + threads as u64)).collect::<Vec<_>>());
        let final_mem = store.policy().unwrap();
        assert_eq!(final_mem.revision, 1 + threads as u64);
        drop(store);
        drop(db);
        // Cold reopen verifies persisted SQL row matches final in-memory state.
        let (_db2, cold) = open_store(&db_path);
        assert_eq!(cold.policy().unwrap(), final_mem);
    }

    #[test]
    fn set_policy_days_rejects_when_pending_shorten_is_in_flight_and_detects_stale_db_cas() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("main.db");
        let (_db, store) = open_store(&db_path);
        let epochs = Epochs {
            policy: 1,
            deletion: 1,
        };
        // Simulate an in-flight / failed pending restriction.
        {
            let mut state = store.state.write().unwrap();
            state.pending = Some("pending-shorten-hash".into());
        }
        assert!(matches!(
            store.set_policy_days(Some(14), None, None, None, epochs.clone()),
            Err(LifecycleError::Stale)
        ));
        assert_eq!(store.policy().unwrap().revision, 1);

        // Clear pending -> update succeeds.
        {
            let mut state = store.state.write().unwrap();
            state.pending = None;
        }
        let updated = store
            .set_policy_days(Some(14), Some(365), None, None, epochs.clone())
            .unwrap();
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.audio_days, 14);
        assert_eq!(updated.work_days, 365);

        // Simulate stale in-memory revision vs DB row -> SQL CAS inside transaction must fail with Stale!
        {
            let mut state = store.state.write().unwrap();
            state.policy.revision = 1;
        }
        assert!(matches!(
            store.set_policy_days(Some(21), None, None, None, epochs),
            Err(LifecycleError::Stale)
        ));
    }
}
