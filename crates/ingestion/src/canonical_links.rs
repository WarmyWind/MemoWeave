//! Reversible canonical source associations. No task/execution/reminder writes.
use crate::{duplicates::*, *};
use memoweave_domain::*;
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
#[path = "canonical_memory.rs"]
mod canonical_memory;
use canonical_memory::TemporaryState;

pub const CANONICAL_CHANGED_TOPIC: &str = "source.canonical.changed";

pub fn canonical_links_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 3,
        tables: &[
            "ing_canonical_edges",
            "ing_canonical_history",
            "ing_canonical_members",
        ],
        sql: "CREATE TABLE ing_canonical_edges(pair_key TEXT PRIMARY KEY,left_key TEXT NOT NULL,right_key TEXT NOT NULL,proof_json TEXT NOT NULL); CREATE INDEX ing_canonical_left ON ing_canonical_edges(left_key); CREATE INDEX ing_canonical_right ON ing_canonical_edges(right_key); CREATE INDEX ing_sources_canonical ON ing_sources(canonical_group); CREATE TABLE ing_canonical_history(operation_id TEXT PRIMARY KEY,generation INTEGER NOT NULL UNIQUE,request_hash TEXT NOT NULL,request_json TEXT NOT NULL,receipt_json TEXT NOT NULL); CREATE TABLE ing_canonical_members(operation_id TEXT NOT NULL,source_key TEXT NOT NULL,PRIMARY KEY(operation_id,source_key)); CREATE INDEX ing_canonical_member_sources ON ing_canonical_members(source_key);",
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CanonicalAction {
    AutoLink {
        probe: DuplicateProbe,
    },
    Detach {
        anchor: EvidenceRef,
        members: Vec<SourceRef>,
        confirmation: EvidenceRef,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalOperation {
    pub operation: RunId,
    pub processing_epochs: Epochs,
    pub use_scope: UseScope,
    pub action: CanonicalAction,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalMember {
    pub source: SourceRef,
    pub previous_group: String,
    pub current_group: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalReceipt {
    pub operation: RunId,
    pub generation: u64,
    pub members: Vec<CanonicalMember>,
    /// Every association change requires downstream dependency invalidation;
    /// it never authorizes a fresh task, execution, or notification.
    pub creates_business_event: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalContract {
    pub operation: CanonicalOperation,
    pub assessment: DuplicateAssessment,
    pub receipt: CanonicalReceipt,
    pub byte_references: ByteReferencePage,
    pub group_status: CanonicalGroupStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalGroupStatus {
    pub group: String,
    pub generation: u64,
    pub current_verified: bool,
    pub needs_review: bool,
    pub checked_edges: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CanonicalMembers {
    pub status: CanonicalGroupStatus,
    pub sources: Vec<SourceRef>,
}
pub type CanonicalGate = Arc<dyn Fn(&CanonicalOperation) -> bool + Send + Sync>;
pub struct CanonicalLinks {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    detector: DuplicateDetector,
    gate: CanonicalGate,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, TemporaryState>>,
}
fn persistence(_: impl std::fmt::Display) -> IngestionError {
    IngestionError::Persistence("canonical_links".into())
}
fn pair_key(a: &str, b: &str) -> String {
    if a < b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}
pub fn canonical_detach_confirmation(anchor: &SourceRef, members: &[SourceRef]) -> String {
    let mut keys = members
        .iter()
        .map(SourceRef::idempotency_key)
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    json!({"action":"detach_canonical_sources","anchor":anchor,"members":keys}).to_string()
}
impl CanonicalLinks {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        detector: DuplicateDetector,
        gate: CanonicalGate,
    ) -> Self {
        Self {
            writer,
            reader,
            sources,
            detector,
            gate,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
        }
    }
    fn group(&self, source: &SourceRef) -> Result<String, IngestionError> {
        self.reader
            .query(|c| {
                c.query_row(
                    "SELECT canonical_group FROM ing_sources WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get(0),
                )
            })
            .map_err(persistence)
    }
    fn live_refs(&self, op: &CanonicalOperation) -> bool {
        (self.gate)(op)
            && match &op.action {
                CanonicalAction::AutoLink { probe } => {
                    probe.use_scope == op.use_scope
                        && [&probe.left, &probe.right].into_iter().all(|e| {
                            self.sources
                                .resolve(e, &op.use_scope)
                                .is_ok_and(|r| r.current_revision == e.source_revision)
                        })
                }
                CanonicalAction::Detach {
                    anchor,
                    confirmation,
                    ..
                } => [anchor, confirmation].into_iter().all(|e| {
                    self.sources
                        .resolve(e, &op.use_scope)
                        .is_ok_and(|r| r.current_revision == e.source_revision)
                }),
            }
    }
    pub fn apply(&self, op: CanonicalOperation) -> Result<CanonicalReceipt, IngestionError> {
        if op.processing_epochs.validate().is_err() || !self.live_refs(&op) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let _edit = self.edits.lock().map_err(persistence)?;
        if let UseScope::RunOnly { run_id } = &op.use_scope {
            let run = *run_id;
            return self.apply_temporary(op, run);
        }
        let request_json = serde_json::to_string(&op).map_err(persistence)?;
        let request_hash = format!("{:x}", Sha256::digest(request_json.as_bytes()));
        let prior = self.reader.query(|c| {
            c.query_row(
                "SELECT request_hash,receipt_json FROM ing_canonical_history WHERE operation_id=?1",
                [op.operation.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        });
        match prior {
            Ok((hash, receipt)) => {
                if hash != request_hash {
                    return Err(IngestionError::Conflict);
                }
                return serde_json::from_str(&receipt).map_err(persistence);
            }
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => (),
            Err(e) => return Err(persistence(e)),
        }
        let (anchors, added, detach) = match &op.action {
            CanonicalAction::AutoLink { probe } => {
                if self.detector.assess(probe)?.decision != DuplicateDecision::SameEvent {
                    return Err(IngestionError::Invalid);
                }
                (
                    vec![probe.left.source.clone(), probe.right.source.clone()],
                    Some((
                        probe.left.source.idempotency_key(),
                        probe.right.source.idempotency_key(),
                    )),
                    BTreeSet::new(),
                )
            }
            CanonicalAction::Detach {
                anchor,
                members,
                confirmation,
            } => {
                if members.is_empty()
                    || members.len() > 256
                    || self
                        .sources
                        .current(&confirmation.source, &op.use_scope)?
                        .kind
                        != SourceKind::UserCorrection
                    || self
                        .sources
                        .resolve(confirmation, &op.use_scope)?
                        .exact_text
                        .as_deref()
                        != Some(canonical_detach_confirmation(&anchor.source, members).as_str())
                {
                    return Err(IngestionError::Invalid);
                }
                (
                    vec![anchor.source.clone()],
                    None,
                    members.iter().map(SourceRef::idempotency_key).collect(),
                )
            }
        };
        let generation = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT COALESCE(MAX(generation),0) FROM ing_canonical_history",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(persistence)?;
        let generation = u64::try_from(generation).map_err(persistence)?;
        let mut records = BTreeMap::<String, SourceRecord>::new();
        let mut groups = BTreeMap::new();
        for anchor in &anchors {
            let group = self.group(anchor)?;
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT current_json FROM ing_sources WHERE canonical_group=?1 LIMIT 257",
                        [&group],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(persistence)?;
            if rows.len() > 256 {
                return Err(IngestionError::Invalid);
            }
            for raw in rows {
                let r: SourceRecord = serde_json::from_str(&raw).map_err(persistence)?;
                self.sources.current(&r.source, &op.use_scope)?;
                let key = r.source.idempotency_key();
                groups.insert(key.clone(), group.clone());
                records.insert(key, r);
            }
        }
        if records.len() > 256 || detach.iter().any(|key| !records.contains_key(key)) {
            return Err(IngestionError::Invalid);
        }
        let mut edges = BTreeSet::<(String, String)>::new();
        for key in records.keys() {
            let rows=self.reader.query(|c|c.query_map("SELECT left_key,right_key FROM ing_canonical_edges WHERE left_key=?1 OR right_key=?1",[key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(persistence)?;
            for (a, b) in rows {
                if !records.contains_key(&a) || !records.contains_key(&b) {
                    return Err(IngestionError::Conflict);
                }
                if detach.contains(&a) == detach.contains(&b) {
                    edges.insert((a, b));
                }
            }
        }
        if let Some((a, b)) = &added {
            edges.insert(if a < b {
                (a.clone(), b.clone())
            } else {
                (b.clone(), a.clone())
            });
        }
        if edges.len() > 1024 {
            return Err(IngestionError::Invalid);
        }
        let mut unseen = records.keys().cloned().collect::<BTreeSet<_>>();
        let mut assignments = BTreeMap::new();
        while let Some(seed) = unseen.pop_first() {
            let group = format!("source:{seed}");
            let mut pending = vec![seed];
            while let Some(key) = pending.pop() {
                assignments.insert(key.clone(), group.clone());
                for (a, b) in &edges {
                    let neighbor = if *a == key {
                        Some(b)
                    } else if *b == key {
                        Some(a)
                    } else {
                        None
                    };
                    if let Some(next) = neighbor
                        && unseen.remove(next)
                    {
                        pending.push(next.clone());
                    }
                }
            }
        }
        let receipt = CanonicalReceipt {
            operation: op.operation,
            generation: generation
                .checked_add(1)
                .filter(|v| *v <= MAX_WIRE_INTEGER)
                .ok_or(IngestionError::Invalid)?,
            members: records
                .iter()
                .map(|(key, r)| CanonicalMember {
                    source: r.source.clone(),
                    previous_group: groups[key].clone(),
                    current_group: assignments[key].clone(),
                })
                .collect(),
            creates_business_event: false,
        };
        let spec = CommandSpec {
            idempotency_key: format!("ing:canonical:{}", op.operation),
            input_hash: request_hash.clone(),
            epochs: op.processing_epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: "ing:canonical:graph".into(),
                expected_revision: generation,
            }],
        };
        let written=self.writer.command(&spec,||{
            if !self.live_refs(&op) || records.values().any(|r|self.sources.current(&r.source,&op.use_scope).is_err()){return Err(StorageError::Rejected("canonical_inputs_unavailable".into()));}Ok(())
        },|tx|{
            if let Some((a,b))=&added {tx.execute("INSERT OR REPLACE INTO ing_canonical_edges VALUES(?1,?2,?3,?4)",rusqlite::params![pair_key(a,b),a.min(b),a.max(b),request_json])?;}
            if !detach.is_empty(){for key in records.keys(){let rows=tx.query_map("SELECT pair_key,left_key,right_key FROM ing_canonical_edges WHERE left_key=?1 OR right_key=?1",[key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?;for (pair,a,b) in rows{if detach.contains(&a)!=detach.contains(&b){tx.execute("DELETE FROM ing_canonical_edges WHERE pair_key=?1",[pair])?;}}}}
            for (key,group) in &assignments{tx.execute("UPDATE ing_sources SET canonical_group=?1 WHERE source_key=?2",rusqlite::params![group,key])?;}
            tx.execute("INSERT INTO ing_canonical_history VALUES(?1,?2,?3,?4,?5)",rusqlite::params![op.operation.to_string(),receipt.generation as i64,request_hash,request_json,serde_json::to_string(&receipt).unwrap()])?;
            for key in records.keys(){tx.execute("INSERT INTO ing_canonical_members VALUES(?1,?2)",rusqlite::params![op.operation.to_string(),key])?;}
            tx.emit(CANONICAL_CHANGED_TOPIC, serde_json::to_value(&receipt).unwrap())?;
            Ok(serde_json::to_value(&receipt).unwrap())
        }).map_err(persistence)?;
        serde_json::from_value(written.result).map_err(persistence)
    }
    /// Recheck active proof revisions/origins. Invalid proof does not make the
    /// remaining recordings independent: retain a conservative family, stop
    /// automatic semantic reuse, and request a fresh review/explicit detach.
    pub fn group_status(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<CanonicalGroupStatus, IngestionError> {
        self.sources.current(source, scope)?;
        let (group, generation, probes) = if let UseScope::RunOnly { run_id } = scope {
            self.temporary_probes(source, *run_id, scope)?
        } else {
            let group = self.group(source)?;
            let generation = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT COALESCE(MAX(generation),0) FROM ing_canonical_history",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .map_err(persistence)?;
            let raw=self.reader.query(|c|c.query_map("SELECT proof_json FROM ing_canonical_edges WHERE left_key IN (SELECT source_key FROM ing_sources WHERE canonical_group=?1) OR right_key IN (SELECT source_key FROM ing_sources WHERE canonical_group=?1) LIMIT 1025",[&group],|r|r.get::<_,String>(0))).map_err(persistence)?;
            let probes = raw
                .into_iter()
                .map(|s| {
                    match serde_json::from_str::<CanonicalOperation>(&s)
                        .map_err(persistence)?
                        .action
                    {
                        CanonicalAction::AutoLink { probe } => Ok(probe),
                        _ => Err(IngestionError::Invalid),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            (
                group,
                u64::try_from(generation).map_err(persistence)?,
                probes,
            )
        };
        let verified = probes.len() <= 1024
            && probes.iter().all(|p| {
                self.detector
                    .assess(p)
                    .is_ok_and(|a| a.decision == DuplicateDecision::SameEvent)
            });
        self.sources.current(source, scope)?;
        let (latest_group, latest_generation) = if let UseScope::RunOnly { run_id } = scope {
            let (group, generation, _) = self.temporary_probes(source, *run_id, scope)?;
            (group, generation)
        } else {
            let generation = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT COALESCE(MAX(generation),0) FROM ing_canonical_history",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .map_err(persistence)?;
            (
                self.group(source)?,
                u64::try_from(generation).map_err(persistence)?,
            )
        };
        if group != latest_group || generation != latest_generation {
            return Err(IngestionError::Conflict);
        }
        Ok(CanonicalGroupStatus {
            group,
            generation,
            current_verified: verified,
            needs_review: !verified,
            checked_edges: probes.len(),
        })
    }
    /// Cheap version check for a commit gate after expensive proof validation.
    pub fn generation(&self, scope: &UseScope) -> Result<u64, IngestionError> {
        if let UseScope::RunOnly { run_id } = scope {
            return self.temporary_generation(*run_id);
        }
        let generation = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT COALESCE(MAX(generation),0) FROM ing_canonical_history",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(persistence)?;
        u64::try_from(generation).map_err(persistence)
    }
    /// Current permitted members. Consumers never query ING's private tables.
    pub fn members(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<CanonicalMembers, IngestionError> {
        let status = self.group_status(source, scope)?;
        let candidates = if let UseScope::RunOnly { run_id } = scope {
            self.temporary_member_sources(*run_id, &status.group)?
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT current_json FROM ing_sources WHERE canonical_group=?1 LIMIT 257",
                        [&status.group],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(persistence)?
                .into_iter()
                .map(|r| {
                    serde_json::from_str::<SourceRecord>(&r)
                        .map(|r| r.source)
                        .map_err(persistence)
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        if candidates.len() > 256 {
            return Err(IngestionError::Invalid);
        }
        let mut sources = candidates
            .into_iter()
            .filter(|s| self.sources.current(s, scope).is_ok())
            .collect::<Vec<_>>();
        if !sources.contains(source) {
            sources.push(source.clone());
        }
        let after = self.group_status(source, scope)?;
        if after.group != status.group
            || after.generation != status.generation
            || after.current_verified != status.current_verified
        {
            return Err(IngestionError::Conflict);
        }
        Ok(CanonicalMembers {
            status: after,
            sources,
        })
    }
    pub fn history(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<CanonicalReceipt>, IngestionError> {
        self.sources.current(source, scope)?;
        if let UseScope::RunOnly { run_id } = scope {
            return self.temporary_history(source, *run_id, scope);
        }
        let receipts = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT h.receipt_json FROM ing_canonical_history h JOIN ing_canonical_members m ON m.operation_id=h.operation_id WHERE m.source_key=?1 ORDER BY h.generation",
                    [source.idempotency_key()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        receipts
            .into_iter()
            .map(|r| serde_json::from_str::<CanonicalReceipt>(&r).map_err(persistence))
            .filter_map(|r| match r {
                Ok(mut r) => {
                    if !r.members.iter().any(|m| m.source == *source) {
                        return None;
                    }
                    r.members
                        .retain(|m| self.sources.current(&m.source, scope).is_ok());
                    Some(Ok(r))
                }
                Err(e) => Some(Err(e)),
            })
            .collect()
    }
}
