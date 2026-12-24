//! Bitemporal fact history. A later system revision need not replace all business time.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, RwLock};

pub fn migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 1,
        tables: &[
            "mem_entities",
            "mem_entity_history",
            "mem_claim_heads",
            "mem_claim_revisions",
            "mem_dependencies",
        ],
        sql: "CREATE TABLE mem_entities(entity_id TEXT PRIMARY KEY,current_json TEXT NOT NULL,name TEXT NOT NULL,scope_project TEXT NOT NULL); CREATE INDEX mem_entities_names ON mem_entities(name,scope_project); CREATE TABLE mem_entity_history(entity_id TEXT NOT NULL,number INTEGER NOT NULL,revision_json TEXT NOT NULL,PRIMARY KEY(entity_id,number)); CREATE TABLE mem_claim_heads(claim_id TEXT PRIMARY KEY,number INTEGER NOT NULL,revision_id TEXT NOT NULL); CREATE TABLE mem_claim_revisions(claim_id TEXT NOT NULL,number INTEGER NOT NULL,revision_id TEXT NOT NULL UNIQUE,project_id TEXT,subject_id TEXT,predicate TEXT NOT NULL,known_from_ms INTEGER NOT NULL,known_until_ms INTEGER,known_until_json TEXT,valid_from_ms INTEGER,valid_until_ms INTEGER,revision_json TEXT NOT NULL,witnesses_json TEXT NOT NULL,PRIMARY KEY(claim_id,number)); CREATE INDEX mem_claim_temporal ON mem_claim_revisions(project_id,subject_id,predicate,known_from_ms,valid_from_ms); CREATE INDEX mem_claim_known ON mem_claim_revisions(known_from_ms,known_until_ms); CREATE TABLE mem_dependencies(claim_id TEXT NOT NULL,number INTEGER NOT NULL,source_key TEXT NOT NULL,source_revision TEXT NOT NULL,PRIMARY KEY(claim_id,number,source_key,source_revision)); CREATE INDEX mem_dependencies_source ON mem_dependencies(source_key);",
    }
}

pub type CatalogGate = Arc<dyn Fn(&Entity) -> bool + Send + Sync>;
pub type MemoryLifecycleGate =
    Arc<dyn Fn(&memoweave_domain::ports::LifecycleCommand) -> bool + Send + Sync>;
pub struct MemoryRepository {
    pub(crate) writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) evidence: Arc<dyn EvidenceResolver>,
    pub(crate) catalog_gate: CatalogGate,
    pub(crate) ephemeral: Mutex<BTreeMap<RunId, Vec<StoredRevision>>>,
    pub(crate) denied_sources: RwLock<BTreeSet<String>>,
    pub(crate) lifecycle_gate: Option<MemoryLifecycleGate>,
    pub(crate) lifecycle_serial: Mutex<()>,
    pub(crate) recovery: Option<Arc<crate::recovery::MemoryRecoveryControl>>,
    pub(crate) published_recovery: bool,
}
#[derive(Clone)]
pub(crate) struct StoredRevision {
    pub(crate) claim: ClaimRevision,
    pub(crate) witnesses: Vec<FieldWitness>,
    pub(crate) operation: Option<(RunId, String)>,
}
pub fn proposal_migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 3,
        tables: &["mem_proposal_commits"],
        sql: "CREATE TABLE mem_proposal_commits(proposal_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,revision_json TEXT NOT NULL);",
    }
}
pub(crate) fn proposal_hash(proposal: &MemoryProposal) -> Result<String, MemoryError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(encoded(proposal)?.as_bytes())
    ))
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub project: Option<EntityId>,
    pub subject: Option<EntityId>,
    pub predicate: Option<String>,
    pub valid_at: TimeMark,
    pub known_at: TimeMark,
    pub include_unknown: bool,
    pub use_scope: UseScope,
    pub limit: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactView {
    pub claim: ClaimRevision,
    /// Latest CAS token; the active historical projection can be older.
    pub head_revision: RevisionRef,
}

pub(crate) fn persistence(_: impl std::fmt::Display) -> MemoryError {
    MemoryError::Persistence("memory_store".into())
}
pub(crate) fn encoded<T: Serialize>(value: &T) -> Result<String, MemoryError> {
    serde_json::to_string(value).map_err(persistence)
}
pub(crate) fn decoded<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, MemoryError> {
    serde_json::from_str(raw).map_err(persistence)
}
pub(crate) fn command(
    key: String,
    hash_input: &str,
    epochs: Epochs,
    cas: Vec<CompareAndSwap>,
) -> CommandSpec {
    CommandSpec {
        idempotency_key: key,
        input_hash: format!("{:x}", Sha256::digest(hash_input.as_bytes())),
        epochs,
        compare_and_swap: cas,
    }
}
pub(crate) fn map_storage(error: StorageError) -> MemoryError {
    match error {
        StorageError::Conflict => MemoryError::Conflict,
        StorageError::Rejected(code) if code == "memory_source_unavailable" => {
            MemoryError::Unavailable
        }
        _ => persistence(error),
    }
}

impl MemoryRepository {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        evidence: Arc<dyn EvidenceResolver>,
        catalog_gate: CatalogGate,
    ) -> Result<Self, MemoryError> {
        let denied = reader
            .query(|c| {
                c.query_map("SELECT source_key FROM mem_source_denials", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(persistence)?;
        Ok(Self {
            writer,
            reader,
            evidence,
            catalog_gate,
            ephemeral: Mutex::new(BTreeMap::new()),
            denied_sources: RwLock::new(denied.into_iter().collect()),
            lifecycle_gate: None,
            lifecycle_serial: Mutex::new(()),
            recovery: None,
            published_recovery: false,
        })
    }
    pub fn with_lifecycle_authority(mut self, gate: MemoryLifecycleGate) -> Self {
        self.lifecycle_gate = Some(gate);
        self
    }
    pub(crate) fn source_support(
        &self,
        body: &ClaimBody,
        witnesses: &[FieldWitness],
        require_current: bool,
    ) -> bool {
        if body.fields.is_empty() {
            return false;
        }
        let resolve = |reference: &EvidenceRef| {
            if !self.denied_sources.read().is_ok_and(|denied| {
                !denied.contains(&reference.source.idempotency_key())
            }) {
                return None;
            }
            self.evidence.resolve(reference, &body.use_scope).ok()
        };
        let mut supported = BTreeSet::new();
        for witness in witnesses {
            let Some(resolved) = resolve(&witness.evidence) else {
                return false;
            };
            if resolved.exact_text.as_deref() == Some(witness.exact_quote.as_str())
                && (!require_current
                    || resolved.current_revision == witness.evidence.source_revision)
            {
                supported.insert(&witness.field);
            }
        }
        // Authorize every citation before returning the body. A single current
        // witness per field is enough to support its value.
        body.fields.keys().all(|field| supported.contains(field))
            && body
                .evidence
                .iter()
                .filter(|reference| !witnesses.iter().any(|w| &w.evidence == *reference))
                .all(|reference| resolve(reference).is_some())
    }
    /// Explicit UI confirmation path. Model output is submitted to the separate
    /// proposal gate; it cannot confer a user/tool authority on itself.
    pub fn confirm_user(
        &self,
        proposal: MemoryProposal,
        known_at: TimeMark,
    ) -> Result<ClaimRevision, MemoryError> {
        if proposal.kind == ProposalKind::Conflict {
            return self.record_conflict(proposal, known_at);
        }
        self.confirm_user_guarded(proposal, known_at, &|| true)
    }
    /// Root's captured feedback/job stamp must remain current at commit. The
    /// guard is bounded/read-only and must not re-enter a writer or R1 store.
    pub fn confirm_user_guarded(
        &self,
        mut proposal: MemoryProposal,
        known_at: TimeMark,
        guard: &dyn Fn() -> bool,
    ) -> Result<ClaimRevision, MemoryError> {
        if !guard() {
            return Err(MemoryError::Unavailable);
        }
        if proposal.kind == ProposalKind::Conflict {
            return Err(MemoryError::ReviewRequired);
        }
        if proposal.candidate.origin != AssertionOrigin::UserStatement
            || !proposal.candidate.verifications.is_empty()
        {
            return Err(MemoryError::Invalid);
        }
        if !proposal.candidate.fields.keys().all(|field| {
            proposal
                .witnesses
                .iter()
                .filter(|w| w.field == *field)
                .any(|w| {
                    self.evidence
                        .resolve(&w.evidence, &proposal.candidate.use_scope)
                        .is_ok_and(|resolved| {
                            resolved.source_kind == SourceKind::UserCorrection
                                && resolved.exact_text.as_deref() == Some(w.exact_quote.as_str())
                        })
                })
        }) {
            return Err(MemoryError::Invalid);
        }
        proposal.candidate.confirmed_by_user = true;
        proposal.producer_identity = "user-interface".into();
        let hash = proposal_hash(&proposal)?;
        if let Some(existing) = self.replay_proposal(&proposal, &hash)? {
            return Ok(existing);
        }
        self.apply_verified_guarded(proposal, known_at, &hash, guard)
    }
    pub(crate) fn replay_proposal(
        &self,
        proposal: &MemoryProposal,
        input_hash: &str,
    ) -> Result<Option<ClaimRevision>, MemoryError> {
        let found = if let UseScope::RunOnly { run_id } = proposal.candidate.use_scope {
            let entry = self
                .ephemeral
                .lock()
                .map_err(persistence)?
                .get(&run_id)
                .and_then(|rows| {
                    rows.iter().find(|entry| {
                        entry
                            .operation
                            .as_ref()
                            .is_some_and(|(id, _)| *id == proposal.proposal_id)
                    })
                })
                .cloned();
            if let Some(entry) = entry {
                if entry.operation.as_ref().unwrap().1 != input_hash {
                    return Err(MemoryError::Conflict);
                }
                Some(entry)
            } else {
                None
            }
        } else {
            let row=self.reader.query(|c|c.query_row("SELECT input_hash,revision_json FROM mem_proposal_commits WHERE proposal_id=?1",[proposal.proposal_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))));
            match row {
                Ok((hash, reference)) => {
                    if hash != input_hash {
                        return Err(MemoryError::Conflict);
                    }
                    Some(self.load(&decoded(&reference)?, &proposal.candidate.use_scope)?)
                }
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(error) => return Err(persistence(error)),
            }
        };
        if let Some(entry) = found {
            if !self.reassessment_allows(&entry.claim.revision)
                || !self.source_support(&entry.claim.body, &entry.witnesses, true)
            {
                return Err(MemoryError::Unavailable);
            }
            Ok(Some(entry.claim))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn apply_verified_guarded(
        &self,
        proposal: MemoryProposal,
        known_at: TimeMark,
        raw_input_hash: &str,
        guard: &dyn Fn() -> bool,
    ) -> Result<ClaimRevision, MemoryError> {
        if !guard() {
            return Err(MemoryError::Unavailable);
        }
        proposal.candidate.validate()?;
        proposal
            .epochs
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        known_at.validate().map_err(|_| MemoryError::Invalid)?;
        if proposal.schema_version != 1
            || matches!(
                proposal.kind,
                ProposalKind::Conflict | ProposalKind::WithdrawCandidate
            )
        {
            return Err(MemoryError::ReviewRequired);
        }
        if !self.source_support(&proposal.candidate, &proposal.witnesses, true) {
            return Err(MemoryError::Unavailable);
        }
        let expected = proposal.expected_revision.clone();
        if (proposal.kind == ProposalKind::Add) != expected.is_none() {
            return Err(MemoryError::Invalid);
        }
        let old = expected
            .as_ref()
            .map(|r| self.load(r, &proposal.candidate.use_scope))
            .transpose()?;
        if old
            .as_ref()
            .is_some_and(|v| known_at.utc < v.claim.known_from.utc)
        {
            return Err(MemoryError::Invalid);
        }
        let id = expected.as_ref().map(|r| r.entity_id).unwrap_or_default();
        let number = expected.as_ref().map(|r| r.number + 1).unwrap_or(1);
        if number > MAX_WIRE_INTEGER {
            return Err(MemoryError::Invalid);
        }
        let close = if matches!(
            proposal.kind,
            ProposalKind::CorrectObservation | ProposalKind::Supplement
        ) {
            Some(
                proposal
                    .corrects
                    .clone()
                    .or_else(|| expected.clone())
                    .ok_or(MemoryError::Invalid)?,
            )
        } else {
            None
        };
        if let Some(target) = &close {
            if target.entity_id != id {
                return Err(MemoryError::Invalid);
            }
            self.load(target, &proposal.candidate.use_scope)?;
        }
        let mut states = BTreeMap::new();
        for (field, value) in &proposal.candidate.fields {
            let prior = old
                .as_ref()
                .filter(|prior| prior.claim.body.fields.get(field) == Some(value))
                .and_then(|prior| prior.claim.field_states.get(field))
                .cloned();
            let state = if proposal.candidate.confirmed_by_user {
                FieldState {
                    origin: AssertionOrigin::UserStatement,
                    confirmed_by_user: true,
                    verifications: prior
                        .as_ref()
                        .map(|state| state.verifications.clone())
                        .unwrap_or_default(),
                }
            } else {
                prior.unwrap_or(FieldState {
                    origin: proposal.candidate.origin.clone(),
                    confirmed_by_user: false,
                    verifications: proposal.candidate.verifications.clone(),
                })
            };
            states.insert(field.clone(), state);
        }
        let claim = ClaimRevision {
            schema_version: 1,
            revision: RevisionRef {
                entity_id: id,
                revision_id: RevisionId::new(),
                number,
            },
            body: proposal.candidate.clone(),
            known_from: known_at.clone(),
            known_until: None,
            change: proposal.kind.clone(),
            supersedes: close.clone().or_else(|| expected.clone()),
            epochs: proposal.epochs.clone(),
            field_states: states,
        };
        if let UseScope::RunOnly { run_id } = proposal.candidate.use_scope {
            let mut runs = self.ephemeral.lock().map_err(persistence)?;
            let entries = runs.entry(run_id).or_default();
            if let Some(existing) = entries.iter().find(|entry| {
                entry
                    .operation
                    .as_ref()
                    .is_some_and(|(id, _)| *id == proposal.proposal_id)
            }) {
                return if existing.operation.as_ref().unwrap().1 == raw_input_hash {
                    Ok(existing.claim.clone())
                } else {
                    Err(MemoryError::Conflict)
                };
            }
            let head = entries
                .iter()
                .filter(|v| v.claim.revision.entity_id == id)
                .max_by_key(|v| v.claim.revision.number);
            if head.map(|h| &h.claim.revision) != expected.as_ref() {
                return Err(MemoryError::Conflict);
            }
            if !guard() {
                return Err(MemoryError::Unavailable);
            }
            if let Some(target) = close {
                let prior = entries
                    .iter_mut()
                    .find(|v| v.claim.revision == target)
                    .ok_or(MemoryError::Conflict)?;
                prior.claim.known_until = Some(known_at);
            }
            entries.push(StoredRevision {
                claim: claim.clone(),
                witnesses: proposal.witnesses,
                operation: Some((proposal.proposal_id, raw_input_hash.into())),
            });
            return Ok(claim);
        }
        let (valid_from, valid_until) = match &claim.body.valid {
            BusinessValidity::Known { from, until } => (
                Some(from.utc.timestamp_millis()),
                until.as_ref().map(|t| t.utc.timestamp_millis()),
            ),
            BusinessValidity::Unknown { .. } => (None, None),
        };
        let spec = CommandSpec {
            idempotency_key: format!("mem:proposal:{}", proposal.proposal_id),
            input_hash: raw_input_hash.into(),
            epochs: proposal.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("claim:{id}"),
                expected_revision: number - 1,
            }],
        };
        let result=self.writer.command(&spec,||if self.source_support(&proposal.candidate,&proposal.witnesses,true)&&guard(){Ok(())}else{Err(StorageError::Rejected("memory_source_unavailable".into()))},|tx|{
            if let Some(target)= &close {
                let changed=tx.execute("UPDATE mem_claim_revisions SET known_until_ms=?1,known_until_json=?2 WHERE claim_id=?3 AND number=?4 AND revision_id=?5 AND known_until_ms IS NULL",rusqlite::params![known_at.utc.timestamp_millis(),serde_json::to_string(&known_at).unwrap(),id.to_string(),target.number as i64,target.revision_id.to_string()])?;
                if changed!=1{return Err(StorageError::Conflict);}
            }
            tx.execute("INSERT INTO mem_claim_revisions VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,NULL,?8,?9,?10,?11)",rusqlite::params![id.to_string(),number as i64,claim.revision.revision_id.to_string(),claim.body.project.map(|id|id.to_string()),claim.body.subject.map(|id|id.to_string()),claim.body.predicate,known_at.utc.timestamp_millis(),valid_from,valid_until,serde_json::to_string(&claim).unwrap(),serde_json::to_string(&proposal.witnesses).unwrap()])?;
            tx.execute("INSERT INTO mem_claim_heads VALUES(?1,?2,?3) ON CONFLICT(claim_id) DO UPDATE SET number=excluded.number,revision_id=excluded.revision_id",rusqlite::params![id.to_string(),number as i64,claim.revision.revision_id.to_string()])?;
            for witness in &proposal.witnesses {tx.execute("INSERT OR IGNORE INTO mem_dependencies VALUES(?1,?2,?3,?4)",rusqlite::params![id.to_string(),number as i64,witness.evidence.source.idempotency_key(),witness.evidence.source_revision.revision_id.to_string()])?;}
            for evidence in &claim.body.evidence {tx.execute("INSERT OR IGNORE INTO mem_dependencies VALUES(?1,?2,?3,?4)",rusqlite::params![id.to_string(),number as i64,evidence.source.idempotency_key(),evidence.source_revision.revision_id.to_string()])?;}
            tx.emit("memory.revised",json!({"revision":claim.revision,"kind":claim.change}))?;
            tx.execute("INSERT INTO mem_proposal_commits VALUES(?1,?2,?3)",[proposal.proposal_id.to_string(),raw_input_hash.to_owned(),serde_json::to_string(&claim.revision).unwrap()])?;
            // STO holds only identifiers; private facts have one lifecycle owner.
            Ok(json!({"revision":claim.revision}))
        }).map_err(map_storage)?;
        let revision: RevisionRef =
            serde_json::from_value(result.result["revision"].clone()).map_err(persistence)?;
        let stored = self.load(&revision, &claim.body.use_scope)?;
        if !self.reassessment_allows(&stored.claim.revision)
            || !self.source_support(&stored.claim.body, &stored.witnesses, true)
        {
            return Err(MemoryError::Unavailable);
        }
        Ok(stored.claim)
    }
    pub(crate) fn load(
        &self,
        revision: &RevisionRef,
        scope: &UseScope,
    ) -> Result<StoredRevision, MemoryError> {
        if let UseScope::RunOnly { run_id } = scope {
            return self
                .ephemeral
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .and_then(|items| items.iter().find(|item| item.claim.revision == *revision))
                .cloned()
                .ok_or(MemoryError::Conflict);
        }
        let row=self.reader.query(|c|c.query_row("SELECT revision_json,witnesses_json,known_until_json FROM mem_claim_revisions WHERE claim_id=?1 AND number=?2 AND revision_id=?3",rusqlite::params![revision.entity_id.to_string(),revision.number as i64,revision.revision_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?)))).map_err(|_|MemoryError::Conflict)?;
        let mut claim: ClaimRevision = decoded(&row.0)?;
        claim.known_until = row.2.as_deref().map(decoded).transpose()?;
        if claim.body.use_scope != *scope {
            return Err(MemoryError::Unavailable);
        }
        Ok(StoredRevision {
            claim,
            witnesses: decoded(&row.1)?,
            operation: None,
        })
    }
    pub fn head_revision(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<RevisionRef, MemoryError> {
        if let UseScope::RunOnly { run_id } = scope {
            return self
                .ephemeral
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .and_then(|items| {
                    items
                        .iter()
                        .filter(|v| v.claim.revision.entity_id == id)
                        .max_by_key(|v| v.claim.revision.number)
                })
                .map(|v| v.claim.revision.clone())
                .ok_or(MemoryError::Unavailable);
        }
        let row = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT number,revision_id FROM mem_claim_heads WHERE claim_id=?1",
                    [id.to_string()],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| MemoryError::Unavailable)?;
        let number = u64::try_from(row.0).map_err(persistence)?;
        if number == 0 || number > MAX_WIRE_INTEGER {
            return Err(MemoryError::Invalid);
        }
        Ok(RevisionRef {
            entity_id: id,
            revision_id: serde_json::from_value(json!(row.1)).map_err(persistence)?,
            number,
        })
    }
    pub fn query(&self, query: &MemoryQuery) -> Result<Vec<FactView>, MemoryError> {
        if query.limit == 0 || query.limit > 1000 {
            return Err(MemoryError::Invalid);
        }
        query
            .valid_at
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        query
            .known_at
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        let mut rows = if let UseScope::RunOnly { run_id } = query.use_scope {
            self.ephemeral
                .lock()
                .map_err(persistence)?
                .get(&run_id)
                .cloned()
                .unwrap_or_default()
        } else {
            let rows=self.reader.query(|c|c.query_map("SELECT revision_json,witnesses_json,known_until_json FROM mem_claim_revisions WHERE known_from_ms<=?1 AND (known_until_ms IS NULL OR known_until_ms>?1) AND (?2 IS NULL OR project_id=?2) AND (?3 IS NULL OR subject_id=?3) AND (?4 IS NULL OR predicate=?4) AND ((valid_from_ms IS NULL AND ?5) OR (valid_from_ms<=?6 AND (valid_until_ms IS NULL OR valid_until_ms>?6))) ORDER BY claim_id,valid_from_ms DESC,known_from_ms DESC,number DESC",rusqlite::params![query.known_at.utc.timestamp_millis(),query.project.map(|id|id.to_string()),query.subject.map(|id|id.to_string()),query.predicate,query.include_unknown,query.valid_at.utc.timestamp_millis()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?)))).map_err(persistence)?;
            rows.into_iter()
                .map(|row| {
                    let mut claim: ClaimRevision = decoded(&row.0)?;
                    claim.known_until = row.2.as_deref().map(decoded).transpose()?;
                    Ok(StoredRevision {
                        claim,
                        witnesses: decoded(&row.1)?,
                        operation: None,
                    })
                })
                .collect::<Result<Vec<_>, MemoryError>>()?
        };
        rows.retain(|row| {
            if row.claim.change == ProposalKind::Conflict {
                return false;
            }
            let claim = &row.claim;
            claim.body.use_scope == query.use_scope
                && claim.known_from.utc <= query.known_at.utc
                && claim
                    .known_until
                    .as_ref()
                    .is_none_or(|end| query.known_at.utc < end.utc)
                && query
                    .project
                    .is_none_or(|id| claim.body.project == Some(id))
                && query
                    .subject
                    .is_none_or(|id| claim.body.subject == Some(id))
                && query
                    .predicate
                    .as_ref()
                    .is_none_or(|s| *s == claim.body.predicate)
                && match &claim.body.valid {
                    BusinessValidity::Known { from, until } => {
                        from.utc <= query.valid_at.utc
                            && until
                                .as_ref()
                                .is_none_or(|end| query.valid_at.utc < end.utc)
                    }
                    BusinessValidity::Unknown { .. } => query.include_unknown,
                }
        });
        rows.sort_by(|a, b| {
            let start = |v: &StoredRevision| match &v.claim.body.valid {
                BusinessValidity::Known { from, .. } => Some(from.utc),
                BusinessValidity::Unknown { .. } => None,
            };
            a.claim
                .revision
                .entity_id
                .to_string()
                .cmp(&b.claim.revision.entity_id.to_string())
                .then_with(|| start(b).cmp(&start(a)))
                .then_with(|| b.claim.known_from.utc.cmp(&a.claim.known_from.utc))
                .then_with(|| b.claim.revision.number.cmp(&a.claim.revision.number))
        });
        let mut seen = BTreeSet::new();
        let mut output = vec![];
        for row in rows {
            if !seen.insert(row.claim.revision.entity_id) {
                continue;
            }
            // Never fall back to an older fact when the winning projection lost support.
            if !self.reassessment_allows(&row.claim.revision)
                || !self.recovery_visible(&row.claim, false)
                || self.recovery_for(&row.claim.revision).is_some_and(|control| !control.selects(&row.claim.revision, query))
                || !self.source_support(&row.claim.body, &row.witnesses, true)
            {
                continue;
            }
            let head_revision =
                self.head_revision(row.claim.revision.entity_id, &query.use_scope)?;
            output.push(FactView {
                claim: row.claim,
                head_revision,
            });
            if output.len() >= query.limit as usize {
                break;
            }
        }
        Ok(output)
    }
    pub fn end_run(&self, run_id: RunId) -> Result<usize, MemoryError> {
        Ok(self
            .ephemeral
            .lock()
            .map_err(persistence)?
            .remove(&run_id)
            .map(|entries| entries.len())
            .unwrap_or(0))
    }
    pub fn dependent_claims(&self, source: &SourceRef) -> Result<Vec<EntityId>, MemoryError> {
        let ids = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT DISTINCT claim_id FROM mem_dependencies WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        ids.into_iter()
            .map(|id| serde_json::from_value(json!(id)).map_err(persistence))
            .collect()
    }
}
