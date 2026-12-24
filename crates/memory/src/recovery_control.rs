//! Current MEM restrictions for the exact set of sources in an older backup.
use crate::{
    repository::{decoded, persistence},
    *,
};
use chrono::{DateTime, Utc};
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::ReadView;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRecoveryControl {
    pub(crate) claims: BTreeMap<EntityId, Vec<ClaimWindow>>,
    pub(crate) entities: BTreeMap<EntityId, RevisionRef>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ClaimWindow {
    pub(crate) revision: RevisionRef,
    project: Option<EntityId>,
    subject: Option<EntityId>,
    predicate_hash: String,
    known_from: TimeMark,
    pub(crate) known_until: Option<TimeMark>,
    valid_from: Option<DateTime<Utc>>,
    valid_until: Option<DateTime<Utc>>,
    conflict: bool,
    proof: Option<ClaimProof>,
}

#[derive(Serialize, Deserialize)]
struct ClaimProof {
    body_hash: String,
    has_head: bool,
    witnesses: Vec<WitnessPosition>,
}

#[derive(Serialize, Deserialize)]
struct WitnessPosition {
    field: String,
    reference: EvidenceRef,
    quote_hash: String,
    current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    literal_bytes: Option<[u32; 2]>,
}

impl WitnessPosition {
    fn new(witness: FieldWitness, current: bool) -> Self {
        let literal_bytes = witness.literal_value.as_deref().and_then(|literal| {
            let start = witness.exact_quote.find(literal)?;
            Some([
                u32::try_from(start).ok()?,
                u32::try_from(start + literal.len()).ok()?,
            ])
        });
        Self {
            field: witness.field,
            reference: witness.evidence,
            quote_hash: sha(witness.exact_quote.as_bytes()),
            current,
            literal_bytes,
        }
    }
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn immutable_claim_hash(claim: &ClaimRevision) -> Result<String, MemoryError> {
    let mut normalized = claim.clone();
    normalized.known_until = None;
    Ok(sha(&serde_json::to_vec(&normalized).map_err(persistence)?))
}

pub(crate) fn evidence_chain(claim: &ClaimRevision) -> impl Iterator<Item = &EvidenceRef> {
    claim
        .body
        .evidence
        .iter()
        .chain(claim.body.verifications.iter().map(|v| &v.evidence))
        .chain(
            claim
                .field_states
                .values()
                .flat_map(|s| s.verifications.iter().map(|v| &v.evidence)),
        )
}

impl MemoryRecoveryControl {
    pub fn is_empty(&self) -> bool {
        self.claims.is_empty() && self.entities.is_empty()
    }

    /// Include selection boundaries for revisions sharing a claim with backed-up
    /// sources, even for a denied revision. Only eligible content has a proof.
    /// The callback returns the old authority and whether the reference is current.
    pub fn collect(
        reader: &ReadView,
        targets: &[SourceRef],
        allowed: impl Fn(&EvidenceRef) -> Option<bool>,
    ) -> Result<Self, MemoryError> {
        let keys = targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let keys = serde_json::to_string(&keys).map_err(persistence)?;
        let rows = reader.query(|db| db.query_map(
            "SELECT r.revision_json, r.witnesses_json, r.known_until_json,
                    NOT EXISTS(SELECT 1 FROM mem_revision_reassessments p WHERE p.revision_id=r.revision_id AND p.usable=0),
                    NOT EXISTS(SELECT 1 FROM mem_dependencies x JOIN mem_source_denials n ON n.source_key=x.source_key WHERE x.claim_id=r.claim_id AND x.number=r.number),
                    EXISTS(SELECT 1 FROM mem_claim_heads h WHERE h.claim_id=r.claim_id)
             FROM mem_claim_revisions r WHERE r.claim_id IN (
                 SELECT d.claim_id FROM mem_dependencies d WHERE d.source_key IN (SELECT value FROM json_each(?1))
             ) ORDER BY r.claim_id,r.number LIMIT 100001",
            [keys], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?, row.get::<_, bool>(4)?, row.get::<_, bool>(5)?)),
        )).map_err(persistence)?;
        if rows.len() > 100_000 {
            return Err(MemoryError::Invalid);
        }
        let mut result = Self::default();
        let mut entity_ids = BTreeSet::new();
        for (raw, raw_witnesses, known_until, usable, not_denied, has_head) in rows {
            let claim: ClaimRevision = decoded(&raw)?;
            if claim.body.use_scope != UseScope::LongTerm {
                return Err(MemoryError::Invalid);
            }
            let witnesses: Vec<FieldWitness> = decoded(&raw_witnesses)?;
            let proof = if usable
                && not_denied
                && evidence_chain(&claim).all(|reference| allowed(reference).is_some())
            {
                let witnesses = witnesses
                    .into_iter()
                    .map(|witness| {
                        let current = allowed(&witness.evidence)?;
                        Some(WitnessPosition::new(witness, current))
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(witnesses) = witnesses.filter(|items| !items.is_empty()) {
                    entity_ids.extend(claim.body.project);
                    entity_ids.extend(claim.body.subject);
                    Some(ClaimProof {
                        body_hash: immutable_claim_hash(&claim)?,
                        has_head,
                        witnesses,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let (valid_from, valid_until) = match &claim.body.valid {
                BusinessValidity::Known { from, until } => {
                    (Some(from.utc), until.as_ref().map(|end| end.utc))
                }
                BusinessValidity::Unknown { .. } => (None, None),
            };
            let id = claim.revision.entity_id;
            result.claims.entry(id).or_default().push(ClaimWindow {
                revision: claim.revision,
                project: claim.body.project,
                subject: claim.body.subject,
                predicate_hash: sha(claim.body.predicate.as_bytes()),
                known_from: claim.known_from,
                known_until: known_until.as_deref().map(decoded).transpose()?,
                valid_from,
                valid_until,
                conflict: claim.change == ProposalKind::Conflict,
                proof,
            });
        }
        let ids = serde_json::to_string(&entity_ids).map_err(persistence)?;
        let entities = reader.query(|db| db.query_map(
            "SELECT current_json FROM mem_entities WHERE entity_id IN (SELECT value FROM json_each(?1))",
            [ids], |row| row.get::<_, String>(0),
        )).map_err(persistence)?;
        for raw in entities {
            let entity: EntityRevision = decoded(&raw)?;
            result.entities.insert(entity.entity.id, entity.revision);
        }
        Ok(result)
    }

    pub(crate) fn window(&self, revision: &RevisionRef) -> Option<&ClaimWindow> {
        let revisions = self.claims.get(&revision.entity_id)?;
        let found = revisions
            .binary_search_by_key(&revision.number, |w| w.revision.number)
            .ok()?;
        (revisions[found].revision == *revision).then_some(&revisions[found])
    }

    pub(crate) fn allows_archived_revision(&self, revision: &RevisionRef) -> bool {
        self.window(revision)
            .is_some_and(|window| window.proof.is_some())
    }

    pub(crate) fn allows_read(
        &self,
        claim: &ClaimRevision,
        historical: bool,
        sources: &dyn EvidenceResolver,
    ) -> bool {
        self.window(&claim.revision)
            .and_then(|window| window.proof.as_ref())
            .is_some_and(|proof| {
                historical
                    || (proof.has_head
                        && claim.body.fields.keys().all(|field| {
                            proof.witnesses.iter().any(|witness| {
                                witness.current
                                    && &witness.field == field
                                    && sources
                                        .resolve(&witness.reference, &UseScope::LongTerm)
                                        .is_ok_and(|resolved| {
                                            resolved.current_revision
                                                == witness.reference.source_revision
                                                && resolved.exact_text.is_some_and(|quote| {
                                                    sha(quote.as_bytes()) == witness.quote_hash
                                                })
                                        })
                            })
                        }))
            })
    }

    pub(crate) fn selects(&self, revision: &RevisionRef, query: &MemoryQuery) -> bool {
        let Some(windows) = self.claims.get(&revision.entity_id) else {
            return false;
        };
        let predicate = query.predicate.as_ref().map(|value| sha(value.as_bytes()));
        let known = query.known_at.utc;
        let valid = query.valid_at.utc;
        windows
            .iter()
            .filter(|row| {
                !row.conflict
                    && row.known_from.utc <= known
                    && row.known_until.as_ref().is_none_or(|end| known < end.utc)
                    && query.project.is_none_or(|id| row.project == Some(id))
                    && query.subject.is_none_or(|id| row.subject == Some(id))
                    && predicate
                        .as_ref()
                        .is_none_or(|hash| &row.predicate_hash == hash)
                    && match row.valid_from {
                        Some(start) => {
                            start <= valid && row.valid_until.is_none_or(|end| valid < end)
                        }
                        None => query.include_unknown,
                    }
            })
            .max_by_key(|row| (row.valid_from, row.known_from.utc, row.revision.number))
            .is_some_and(|row| row.revision == *revision)
    }
}

impl ClaimWindow {
    pub(crate) fn restore_witnesses(
        &self,
        claim: &ClaimRevision,
        sources: &dyn EvidenceResolver,
    ) -> Result<Option<Vec<FieldWitness>>, MemoryError> {
        let Some(proof) = &self.proof else {
            return Ok(None);
        };
        if immutable_claim_hash(claim)? != proof.body_hash {
            return Err(MemoryError::Conflict);
        }
        if !evidence_chain(claim)
            .all(|reference| sources.resolve(reference, &UseScope::LongTerm).is_ok())
        {
            return Ok(None);
        }
        let mut restored = Vec::new();
        for witness in &proof.witnesses {
            let Some(quote) = sources
                .resolve(&witness.reference, &UseScope::LongTerm)
                .ok()
                .and_then(|resolved| resolved.exact_text)
            else {
                return Ok(None);
            };
            if sha(quote.as_bytes()) != witness.quote_hash {
                return Ok(None);
            }
            let literal_value = witness
                .literal_bytes
                .map(|[start, end]| {
                    quote
                        .get(start as usize..end as usize)
                        .map(str::to_owned)
                        .ok_or(MemoryError::Invalid)
                })
                .transpose()?;
            restored.push(FieldWitness {
                field: witness.field.clone(),
                evidence: witness.reference.clone(),
                exact_quote: quote,
                literal_value,
            });
        }
        let all_fields = claim
            .body
            .fields
            .keys()
            .all(|field| restored.iter().any(|w| &w.field == field));
        Ok(all_fields.then_some(restored))
    }
}
