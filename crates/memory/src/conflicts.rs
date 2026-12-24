//! A disputed alternative has its own ID. It never replaces the target's head.
use crate::{
    repository::{StoredRevision, encoded, persistence, proposal_hash},
    *,
};
use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, CompareAndSwap, StorageError};
use serde_json::json;
use std::collections::BTreeMap;
impl MemoryRepository {
    pub fn record_conflict(
        &self,
        proposal: MemoryProposal,
        known_at: TimeMark,
    ) -> Result<ClaimRevision, MemoryError> {
        if proposal.candidate.origin != AssertionOrigin::UserStatement
            || !proposal.candidate.verifications.is_empty()
            || proposal.witnesses.iter().any(|w| {
                !self
                    .evidence
                    .resolve(&w.evidence, &proposal.candidate.use_scope)
                    .is_ok_and(|r| {
                        r.source_kind == SourceKind::UserCorrection
                            && r.exact_text.as_deref() == Some(&w.exact_quote)
                    })
            })
        {
            return Err(MemoryError::Invalid);
        }
        let hash = proposal_hash(&proposal)?;
        self.insert_conflict(proposal, known_at, &hash)
    }
    pub(crate) fn insert_conflict(
        &self,
        proposal: MemoryProposal,
        known_at: TimeMark,
        hash: &str,
    ) -> Result<ClaimRevision, MemoryError> {
        self.insert_conflict_guarded(proposal, known_at, hash, &|| true)
    }
    pub(crate) fn insert_conflict_guarded(
        &self,
        mut proposal: MemoryProposal,
        known_at: TimeMark,
        hash: &str,
        guard: &dyn Fn() -> bool,
    ) -> Result<ClaimRevision, MemoryError> {
        if !guard() {
            return Err(MemoryError::Unavailable);
        }
        proposal.candidate.validate()?;
        known_at.validate().map_err(|_| MemoryError::Invalid)?;
        proposal
            .epochs
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        if proposal.kind != ProposalKind::Conflict
            || !self.source_support(&proposal.candidate, &proposal.witnesses, true)
        {
            return Err(MemoryError::Unavailable);
        }
        if let Some(existing) = self.replay_proposal(&proposal, hash)? {
            return Ok(existing);
        }
        let target = proposal
            .expected_revision
            .clone()
            .ok_or(MemoryError::Invalid)?;
        let old = self.load(&target, &proposal.candidate.use_scope)?;
        if old.claim.change == ProposalKind::Conflict
            || old.claim.body.project != proposal.candidate.project
            || old.claim.body.subject != proposal.candidate.subject
            || old.claim.body.predicate != proposal.candidate.predicate
            || old.claim.body.fields == proposal.candidate.fields
            || known_at.utc < old.claim.known_from.utc
        {
            return Err(MemoryError::Invalid);
        }
        proposal.candidate.confirmed_by_user = false;
        let live = || {
            guard()
                && self
                    .head_revision(target.entity_id, &proposal.candidate.use_scope)
                    .is_ok_and(|h| h == target)
                && self.source_support(&proposal.candidate, &proposal.witnesses, true)
        };
        if !live() {
            return Err(MemoryError::Conflict);
        }
        let claim = ClaimRevision {
            schema_version: 1,
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            body: proposal.candidate.clone(),
            known_from: known_at.clone(),
            known_until: None,
            change: ProposalKind::Conflict,
            supersedes: Some(target.clone()),
            epochs: proposal.epochs.clone(),
            field_states: proposal
                .candidate
                .fields
                .keys()
                .map(|f| {
                    (
                        f.clone(),
                        FieldState {
                            origin: proposal.candidate.origin.clone(),
                            confirmed_by_user: false,
                            verifications: vec![],
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        };
        if let UseScope::RunOnly { run_id } = proposal.candidate.use_scope {
            let mut runs = self.ephemeral.lock().map_err(persistence)?;
            let rows = runs.entry(run_id).or_default();
            if rows.len() >= 16384 {
                return Err(MemoryError::Unavailable);
            }
            // Recheck against the already-locked provider state.
            if !guard()
                || rows
                    .iter()
                    .filter(|r| r.claim.revision.entity_id == target.entity_id)
                    .max_by_key(|r| r.claim.revision.number)
                    .is_none_or(|r| r.claim.revision != target)
            {
                return Err(MemoryError::Conflict);
            }
            rows.push(StoredRevision {
                claim: claim.clone(),
                witnesses: proposal.witnesses,
                operation: Some((proposal.proposal_id, hash.into())),
            });
            return Ok(claim);
        }
        let (from, until) = match &claim.body.valid {
            BusinessValidity::Known { from, until } => (
                Some(from.utc.timestamp_millis()),
                until.as_ref().map(|t| t.utc.timestamp_millis()),
            ),
            _ => (None, None),
        };
        let spec = CommandSpec {
            idempotency_key: format!("mem:proposal:{}", proposal.proposal_id),
            input_hash: hash.into(),
            epochs: proposal.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("claim:{}", claim.revision.entity_id),
                expected_revision: 0,
            }],
        };
        let result=self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("conflict_input_stale".into()))},|tx|{
            tx.execute("INSERT INTO mem_claim_revisions VALUES(?1,1,?2,?3,?4,?5,?6,NULL,NULL,?7,?8,?9,?10)",rusqlite::params![claim.revision.entity_id.to_string(),claim.revision.revision_id.to_string(),claim.body.project.map(|id|id.to_string()),claim.body.subject.map(|id|id.to_string()),claim.body.predicate,known_at.utc.timestamp_millis(),from,until,encoded(&claim).unwrap(),encoded(&proposal.witnesses).unwrap()])?;
            tx.execute("INSERT INTO mem_claim_heads VALUES(?1,1,?2)",[claim.revision.entity_id.to_string(),claim.revision.revision_id.to_string()])?;
            for w in &proposal.witnesses{tx.execute("INSERT OR IGNORE INTO mem_dependencies VALUES(?1,1,?2,?3)",[claim.revision.entity_id.to_string(),w.evidence.source.idempotency_key(),w.evidence.source_revision.revision_id.to_string()])?;}
            tx.execute("INSERT INTO mem_proposal_commits VALUES(?1,?2,?3)",[proposal.proposal_id.to_string(),hash.into(),encoded(&claim.revision).unwrap()])?;tx.emit("memory.conflict.recorded",json!({"revision":claim.revision,"target":target}))?;Ok(json!({"revision":claim.revision}))
        }).map_err(persistence)?;
        let revision: RevisionRef =
            serde_json::from_value(result.result["revision"].clone()).map_err(persistence)?;
        self.read_fact(&revision, &claim.body.use_scope, false)
            .map(|v| v.claim)
    }
    pub fn conflict_resolution_confirmation(revision: &RevisionRef) -> String {
        json!({"action":"resolve_memory_conflict","conflict":revision}).to_string()
    }
    pub fn resolve_conflict(
        &self,
        revision: &RevisionRef,
        confirmation: &EvidenceRef,
        scope: &UseScope,
        known_at: TimeMark,
        epochs: Epochs,
    ) -> Result<(), MemoryError> {
        known_at.validate().map_err(|_| MemoryError::Invalid)?;
        let expected = Self::conflict_resolution_confirmation(revision);
        let live = || {
            self.evidence.resolve(confirmation, scope).is_ok_and(|r| {
                r.source_kind == SourceKind::UserCorrection
                    && r.current_revision == confirmation.source_revision
                    && r.exact_text.as_deref() == Some(&expected)
            })
        };
        if !live() {
            return Err(MemoryError::Unavailable);
        }
        let row = self.load(revision, scope)?;
        if row.claim.change != ProposalKind::Conflict || known_at.utc < row.claim.known_from.utc {
            return Err(MemoryError::Invalid);
        }
        if let Some(until) = row.claim.known_until {
            return if until == known_at {
                Ok(())
            } else {
                Err(MemoryError::Conflict)
            };
        }
        if let UseScope::RunOnly { run_id } = scope {
            let mut runs = self.ephemeral.lock().map_err(persistence)?;
            let row = runs
                .get_mut(run_id)
                .and_then(|r| r.iter_mut().find(|r| r.claim.revision == *revision))
                .ok_or(MemoryError::Unavailable)?;
            row.claim.known_until = Some(known_at);
            return Ok(());
        }
        let spec = CommandSpec {
            idempotency_key: format!("mem:resolve-conflict:{}", revision.revision_id),
            input_hash: format!(
                "{:x}",
                sha2::Sha256::digest(encoded(&(revision, confirmation, &known_at))?.as_bytes())
            ),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("conflict_resolution_stale".into()))},|tx|{tx.execute("UPDATE mem_claim_revisions SET known_until_ms=?1,known_until_json=?2 WHERE revision_id=?3 AND known_until_ms IS NULL",rusqlite::params![known_at.utc.timestamp_millis(),encoded(&known_at).unwrap(),revision.revision_id.to_string()])?;tx.emit("memory.conflict.resolved",json!({"revision":revision}))?;Ok(json!({"resolved":true}))}).map_err(persistence)?;
        Ok(())
    }
}
use sha2::Digest;
