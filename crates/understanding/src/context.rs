//! Volatile, versioned foreground context. Context references never add evidence.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::duplicates::CaptureOrigin;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::{Channel, UseScope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroize;

pub const CURRENT_OBJECT_TTL_MS: u64 = 30_000;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextInstant {
    pub boot: BootId,
    pub monotonic_ms: u64,
    pub wall: TimeMark,
}
pub type ContextClock = Arc<dyn Fn() -> ContextInstant + Send + Sync>;
pub type ContextUpdateGate = Arc<dyn Fn(&ContextUpdate) -> bool + Send + Sync>;
pub type ContextReadGate = Arc<dyn Fn(&ContextRead) -> bool + Send + Sync>;

/// Only the composition root may establish native foreground generations,
/// trusted source origins, task membership and exact bound object versions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextUpdate {
    pub operation: RunId,
    pub session: RunId,
    pub expected: Option<RevisionRef>,
    pub foreground_generation: u64,
    pub captured: ContextInstant,
    pub project: Option<EntityId>,
    pub task: Option<EntityId>,
    pub object: Option<ObjectBinding>,
    pub goal: Option<String>,
    pub evidence: Vec<EvidenceRef>,
    pub unknowns: Vec<String>,
    pub origin: CaptureOrigin,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
fn wipe_object(object: &mut Option<ObjectBinding>) {
    match object {
        Some(ObjectBinding::Visible { label, .. }) => label.zeroize(),
        Some(ObjectBinding::Unknown { reason, .. }) => reason.zeroize(),
        _ => {}
    }
}
impl Drop for ContextUpdate {
    fn drop(&mut self) {
        if let Some(goal) = &mut self.goal {
            goal.zeroize();
        }
        for unknown in &mut self.unknowns {
            unknown.zeroize();
        }
        wipe_object(&mut self.object);
    }
}
impl Drop for ContextSnapshot {
    fn drop(&mut self) {
        if let Some(goal) = &mut self.goal {
            goal.zeroize();
        }
        for unknown in &mut self.unknowns {
            unknown.zeroize();
        }
        wipe_object(&mut self.current_object);
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextRead {
    pub session: RunId,
    pub foreground_generation: u64,
    pub use_scope: UseScope,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextFreshness {
    Current,
    Expired,
    ForegroundChanged,
    BootChanged,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextView {
    pub evidence: Vec<EvidenceRef>,
    pub snapshot: ContextSnapshot,
    pub freshness: ContextFreshness,
    pub origin: CaptureOrigin,
    pub may_propose_new_work: bool,
    pub adds_independent_support: bool,
}
#[derive(Clone)]
struct Entry {
    update: ContextUpdate,
    view: ContextView,
    fingerprint: String,
}
pub struct ContextTracker {
    pub(crate) sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    clock: ContextClock,
    update_gate: ContextUpdateGate,
    pub(crate) read_gate: ContextReadGate,
    entries: Mutex<BTreeMap<RunId, Entry>>,
}
impl ContextTracker {
    pub fn invalidate_all(&self) -> Result<(), UnderstandingError> {
        self.entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?
            .clear();
        Ok(())
    }

    pub(crate) fn invalidate_matching(
        &self,
        affected: &dyn Fn(&EvidenceRef) -> bool,
    ) -> Result<(), UnderstandingError> {
        self.entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?
            .retain(|_, entry| {
                !entry
                    .update
                    .evidence
                    .iter()
                    .chain(&entry.view.evidence)
                    .any(affected)
            });
        Ok(())
    }
    pub fn new(
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        clock: ContextClock,
        update_gate: ContextUpdateGate,
        read_gate: ContextReadGate,
    ) -> Self {
        Self {
            sources,
            memory,
            clock,
            update_gate,
            read_gate,
            entries: Mutex::new(BTreeMap::new()),
        }
    }
    pub(crate) fn now(&self) -> ContextInstant {
        (self.clock)()
    }
    pub(crate) fn source_live(&self, reference: &EvidenceRef, scope: &UseScope) -> bool {
        self.sources
            .resolve(reference, scope)
            .is_ok_and(|r| r.current_revision == reference.source_revision)
    }
    fn update_live(&self, update: &ContextUpdate) -> bool {
        (self.update_gate)(update)
            && update
                .evidence
                .iter()
                .all(|r| self.source_live(r, &update.use_scope))
            && update.project.is_none_or(|id| {
                self.memory
                    .resolve_entity(id)
                    .is_ok_and(|e| e.entity.kind == EntityKind::Project)
            })
    }
    pub fn replace(&self, update: ContextUpdate) -> Result<ContextView, UnderstandingError> {
        let now = self.now();
        let read_stamp = ContextRead {
            session: update.session,
            foreground_generation: update.foreground_generation,
            use_scope: update.use_scope.clone(),
            epochs: update.epochs.clone(),
        };
        if !(self.read_gate)(&read_stamp) {
            return Err(UnderstandingError::Unavailable);
        }
        if update.evidence.is_empty()
            || update.evidence.len() > 64
            || update.unknowns.len() > 32
            || update.unknowns.iter().any(|s| s.len() > 1024)
            || update.goal.as_ref().is_some_and(|s| s.len() > 4096)
            || update.foreground_generation == 0
            || update.foreground_generation > MAX_WIRE_INTEGER
            || update.epochs.validate().is_err()
            || update.captured.wall.validate().is_err()
            || update.captured.boot != now.boot
            || update.captured.monotonic_ms > now.monotonic_ms
            || update.captured.monotonic_ms > MAX_WIRE_INTEGER
            || now.monotonic_ms - update.captured.monotonic_ms >= CURRENT_OBJECT_TTL_MS
        {
            return Err(UnderstandingError::Invalid);
        }
        match &update.object {
            Some(ObjectBinding::Visible {
                label,
                window_resource,
                evidence,
            }) => {
                if label.len() > 2048
                    || window_resource.channel != Channel::Window
                    || !update.evidence.contains(evidence)
                {
                    return Err(UnderstandingError::Invalid);
                }
            }
            Some(ObjectBinding::Bound {
                object_id,
                file_resource,
                version,
                evidence,
            }) => {
                if file_resource.channel != Channel::File
                    || version.entity_id != *object_id
                    || version.number == 0
                    || version.number > MAX_WIRE_INTEGER
                    || !update.evidence.contains(evidence)
                {
                    return Err(UnderstandingError::Invalid);
                }
            }
            Some(ObjectBinding::Unknown { reason, candidates })
                if reason.len() > 1024 || candidates.len() > 128 =>
            {
                return Err(UnderstandingError::Invalid);
            }
            _ => {}
        }
        if !self.update_live(&update) || !(self.read_gate)(&read_stamp) {
            return Err(UnderstandingError::Unavailable);
        }
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&update).map_err(|_| UnderstandingError::Invalid)?)
        );
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?;
        let previous = entries.get(&update.session);
        if let Some(old) = previous {
            if old.update.operation == update.operation {
                return if old.fingerprint == fingerprint
                    && self.update_live(&update)
                    && (self.read_gate)(&read_stamp)
                {
                    Ok(old.view.clone())
                } else {
                    Err(UnderstandingError::Invalid)
                };
            }
            if update.expected.as_ref() != Some(&old.view.snapshot.revision)
                || old.update.use_scope != update.use_scope
                || update.foreground_generation < old.update.foreground_generation
                || update.captured.boot == old.update.captured.boot
                    && update.captured.monotonic_ms < old.update.captured.monotonic_ms
            {
                return Err(UnderstandingError::Invalid);
            }
        } else if update.expected.is_some() || entries.len() >= 64 {
            return Err(UnderstandingError::Invalid);
        }
        let revision = RevisionRef {
            entity_id: previous.map_or_else(EntityId::new, |e| e.view.snapshot.revision.entity_id),
            revision_id: RevisionId::new(),
            number: previous.map_or(1, |e| e.view.snapshot.revision.number + 1),
        };
        if revision.number == 0 || revision.number > MAX_WIRE_INTEGER {
            return Err(UnderstandingError::Invalid);
        }
        let mut expires = update.captured.wall.clone();
        expires.utc = expires
            .utc
            .checked_add_signed(chrono::Duration::milliseconds(CURRENT_OBJECT_TTL_MS as i64))
            .ok_or(UnderstandingError::Invalid)?;
        let mut watermarks = vec![];
        for r in &update.evidence {
            if !watermarks.contains(&r.source_revision) {
                watermarks.push(r.source_revision.clone());
            }
        }
        let view = ContextView {
            evidence: update.evidence.clone(),
            snapshot: ContextSnapshot {
                revision,
                current_project: update.project,
                current_task: update.task,
                current_object: update.object.clone(),
                goal: update.goal.clone(),
                source_watermarks: watermarks,
                unknowns: update.unknowns.clone(),
                observed_at: update.captured.wall.clone(),
                expires_at: expires,
                epochs: update.epochs.clone(),
            },
            freshness: ContextFreshness::Current,
            origin: update.origin,
            may_propose_new_work: update.origin == CaptureOrigin::Original,
            adds_independent_support: false,
        };
        let final_now = self.now();
        if !self.update_live(&update)
            || !(self.read_gate)(&read_stamp)
            || final_now.boot != update.captured.boot
            || final_now.monotonic_ms < update.captured.monotonic_ms
            || final_now.monotonic_ms - update.captured.monotonic_ms >= CURRENT_OBJECT_TTL_MS
            || !view.snapshot.is_fresh(&final_now.wall, &update.epochs)
        {
            return Err(UnderstandingError::Unavailable);
        }
        entries.insert(
            update.session,
            Entry {
                update,
                view: view.clone(),
                fingerprint,
            },
        );
        Ok(view)
    }
    pub fn read(&self, query: &ContextRead) -> Result<Option<ContextView>, UnderstandingError> {
        if query.epochs.validate().is_err() || !(self.read_gate)(query) {
            return Err(UnderstandingError::Unavailable);
        }
        let Some(entry) = self
            .entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?
            .get(&query.session)
            .cloned()
        else {
            return Ok(None);
        };
        if entry.update.use_scope != query.use_scope
            || entry.update.epochs != query.epochs
            || !self.update_live(&entry.update)
        {
            return Err(UnderstandingError::Unavailable);
        }
        let now = self.now();
        let mut view = entry.view.clone();
        view.freshness = if now.boot != entry.update.captured.boot {
            ContextFreshness::BootChanged
        } else if query.foreground_generation != entry.update.foreground_generation {
            ContextFreshness::ForegroundChanged
        } else if now.monotonic_ms < entry.update.captured.monotonic_ms
            || now.monotonic_ms - entry.update.captured.monotonic_ms >= CURRENT_OBJECT_TTL_MS
            || !view.snapshot.is_fresh(&now.wall, &query.epochs)
        {
            ContextFreshness::Expired
        } else {
            ContextFreshness::Current
        };
        view.may_propose_new_work &= view.freshness == ContextFreshness::Current;
        if !(self.read_gate)(query)
            || !self.update_live(&entry.update)
            || self
                .entries
                .lock()
                .map_err(|_| UnderstandingError::Persistence)?
                .get(&query.session)
                .is_none_or(|e| e.view.snapshot.revision != view.snapshot.revision)
        {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(Some(view))
    }
    pub fn end_run(&self, run: RunId) -> Result<usize, UnderstandingError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?;
        let before = entries.len();
        entries.retain(|_, e| e.update.use_scope != UseScope::RunOnly { run_id: run });
        Ok(before - entries.len())
    }
    pub fn clear_session(&self, session: RunId) -> Result<(), UnderstandingError> {
        self.entries
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?
            .remove(&session);
        Ok(())
    }
}
