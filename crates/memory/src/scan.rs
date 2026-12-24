//! Provider-owned bitemporal selection; identifiers are not access capabilities.
use crate::{
    repository::{decoded, persistence},
    *,
};
use memoweave_domain::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimRevisionSet {
    pub head_revision: RevisionRef,
    pub primary: RevisionRef,
    pub conflicts: Vec<RevisionRef>,
}
impl MemoryRepository {
    pub fn read_selected_fact(
        &self,
        revision: &RevisionRef,
        expected_head: &RevisionRef,
        scope: &UseScope,
        historical: bool,
    ) -> Result<FactView, MemoryError> {
        let fact = self.read_fact(revision, scope, historical)?;
        if fact.head_revision != *expected_head {
            return Err(MemoryError::Conflict);
        }
        Ok(fact)
    }
    pub fn read_fact(
        &self,
        revision: &RevisionRef,
        scope: &UseScope,
        historical_explanation: bool,
    ) -> Result<FactView, MemoryError> {
        let stored = self.load(revision, scope)?;
        if !historical_explanation && !self.reassessment_allows(revision)
            || !self.recovery_visible(&stored.claim, historical_explanation)
            || !self.source_support(
                &stored.claim.body,
                &stored.witnesses,
                !historical_explanation,
            )
        {
            return Err(MemoryError::Unavailable);
        }
        let head_revision = self.head_revision(revision.entity_id, scope)?;
        Ok(FactView {
            claim: stored.claim,
            head_revision,
        })
    }
    /// Full revision-ID selection at fixed business/knowledge points. Reading a
    /// selected revision still requires read_fact's current-source check.
    pub fn snapshot_claims(
        &self,
        query: &MemoryQuery,
    ) -> Result<Vec<ClaimRevisionSet>, MemoryError> {
        query
            .valid_at
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        query
            .known_at
            .validate()
            .map_err(|_| MemoryError::Invalid)?;
        let mut heads: BTreeMap<EntityId, RevisionRef> = BTreeMap::new();
        let mut claims = if let UseScope::RunOnly { run_id } = &query.use_scope {
            self.ephemeral
                .lock()
                .map_err(persistence)?
                .get(run_id)
                .map(|r| r.iter().map(|r| r.claim.clone()).collect())
                .unwrap_or_default()
        } else {
            let rows=self.reader.query(|c|c.query_map("SELECT r.revision_json,r.known_until_json,h.number,h.revision_id FROM mem_claim_revisions r JOIN mem_claim_heads h ON h.claim_id=r.claim_id WHERE known_from_ms<=?1 AND (known_until_ms IS NULL OR known_until_ms>?1) AND (?2 IS NULL OR project_id=?2) AND (?3 IS NULL OR subject_id=?3) AND (?4 IS NULL OR predicate=?4) AND ((valid_from_ms IS NULL AND ?5) OR (valid_from_ms<=?6 AND (valid_until_ms IS NULL OR valid_until_ms>?6))) ORDER BY r.claim_id,valid_from_ms DESC,known_from_ms DESC,r.number DESC",rusqlite::params![query.known_at.utc.timestamp_millis(),query.project.map(|p|p.to_string()),query.subject.map(|p|p.to_string()),query.predicate,query.include_unknown,query.valid_at.utc.timestamp_millis()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?)))).map_err(persistence)?;
            rows.into_iter()
                .map(|(raw, until, head_number, head_id)| {
                    let mut claim: ClaimRevision = decoded(&raw)?;
                    claim.known_until = until.as_deref().map(decoded).transpose()?;
                    let head_revision = RevisionRef {
                        entity_id: claim.revision.entity_id,
                        revision_id: serde_json::from_value(serde_json::json!(head_id))
                            .map_err(persistence)?,
                        number: u64::try_from(head_number).map_err(persistence)?,
                    };
                    if head_revision.number == 0 || head_revision.number > MAX_WIRE_INTEGER {
                        return Err(MemoryError::Invalid);
                    }
                    heads.insert(claim.revision.entity_id, head_revision);
                    Ok(claim)
                })
                .collect::<Result<Vec<_>, MemoryError>>()?
        };
        for c in &claims {
            heads
                .entry(c.revision.entity_id)
                .and_modify(|h| {
                    if h.number < c.revision.number {
                        *h = c.revision.clone();
                    }
                })
                .or_insert_with(|| c.revision.clone());
        }
        claims.retain(|c| {
            c.body.use_scope == query.use_scope
                && c.known_from.utc <= query.known_at.utc
                && c.known_until
                    .as_ref()
                    .is_none_or(|e| query.known_at.utc < e.utc)
                && query.project.is_none_or(|p| c.body.project == Some(p))
                && query.subject.is_none_or(|p| c.body.subject == Some(p))
                && query
                    .predicate
                    .as_ref()
                    .is_none_or(|p| *p == c.body.predicate)
                && match &c.body.valid {
                    BusinessValidity::Known { from, until } => {
                        from.utc <= query.valid_at.utc
                            && until.as_ref().is_none_or(|u| query.valid_at.utc < u.utc)
                    }
                    BusinessValidity::Unknown { .. } => query.include_unknown,
                }
        });
        claims.sort_by(|a, b| {
            let from = |c: &ClaimRevision| match &c.body.valid {
                BusinessValidity::Known { from, .. } => Some(from.utc),
                _ => None,
            };
            a.revision
                .entity_id
                .cmp(&b.revision.entity_id)
                .then_with(|| from(b).cmp(&from(a)))
                .then_with(|| b.known_from.utc.cmp(&a.known_from.utc))
                .then_with(|| b.revision.number.cmp(&a.revision.number))
        });
        let mut groups: BTreeMap<EntityId, Vec<ClaimRevision>> = BTreeMap::new();
        let mut alternatives = vec![];
        for claim in claims {
            if claim.change == ProposalKind::Conflict {
                alternatives.push(claim);
            } else {
                groups
                    .entry(claim.revision.entity_id)
                    .or_default()
                    .push(claim);
            }
        }
        for claim in alternatives {
            if let Some(target) = &claim.supersedes
                && let Some(group) = groups.get_mut(&target.entity_id)
            {
                group.push(claim);
            }
        }
        Ok(groups
            .into_values()
            .filter_map(|claims| {
                let primary = claims.first()?;
                if self.recovery_for(&primary.revision).is_some_and(|control| !control.selects(&primary.revision, query)) {
                    return None;
                }
                let conflicts = claims
                    .iter()
                    .skip(1)
                    .filter(|c| c.change == ProposalKind::Conflict)
                    .map(|c| c.revision.clone())
                    .collect::<Vec<_>>();
                Some(ClaimRevisionSet {
                    head_revision: heads.get(&primary.revision.entity_id)?.clone(),
                    primary: primary.revision.clone(),
                    conflicts,
                })
            })
            .collect())
    }
}
