//! Bounded current facts for source-backed consumers. Matching an ID is not an
//! access grant: all evidence and current heads are checked by the MEM owner.
use crate::{
    repository::{decoded, persistence},
    *,
};
use memoweave_domain::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceFacts {
    pub items: Vec<FactView>,
    pub truncated: bool,
}
impl MemoryRepository {
    pub fn source_facts(
        &self,
        sources: &[SourceRef],
        at: &TimeMark,
        limit: u32,
    ) -> Result<SourceFacts, MemoryError> {
        at.validate().map_err(|_| MemoryError::Invalid)?;
        if sources.is_empty()
            || sources.len() > 100
            || limit == 0
            || limit > 128
            || sources.iter().any(|s| s.validate().is_err())
        {
            return Err(MemoryError::Invalid);
        }
        let keys = serde_json::to_string(
            &sources
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<Vec<_>>(),
        )
        .map_err(persistence)?;
        // Select only current heads, plus an older business version that is
        // still valid now. Known-closed corrections cannot reappear as current.
        let rows=self.reader.query(|c|c.query_map("WITH interested AS (SELECT DISTINCT claim_id FROM mem_dependencies WHERE source_key IN (SELECT value FROM json_each(?1))), eligible AS (SELECT r.*,row_number() OVER(PARTITION BY r.claim_id ORDER BY r.valid_from_ms DESC,r.known_from_ms DESC,r.number DESC) AS rank FROM mem_claim_revisions r JOIN interested i ON i.claim_id=r.claim_id WHERE r.known_from_ms<=?2 AND (r.known_until_ms IS NULL OR r.known_until_ms>?2) AND (r.valid_from_ms IS NULL OR (r.valid_from_ms<=?2 AND (r.valid_until_ms IS NULL OR r.valid_until_ms>?2)))) SELECT DISTINCT r.revision_json,h.number,h.revision_id FROM eligible r JOIN mem_dependencies d ON d.claim_id=r.claim_id AND d.number=r.number JOIN mem_claim_heads h ON h.claim_id=r.claim_id WHERE r.rank=1 AND d.source_key IN (SELECT value FROM json_each(?1)) ORDER BY r.known_from_ms DESC,r.claim_id,r.number DESC LIMIT 1001",rusqlite::params![keys,at.utc.timestamp_millis()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?)))).map_err(persistence)?;
        let mut output = SourceFacts {
            items: vec![],
            truncated: rows.len() > 1000,
        };
        for (raw, number, id) in rows.into_iter().take(1000) {
            let claim: ClaimRevision = decoded(&raw)?;
            let head = RevisionRef {
                entity_id: claim.revision.entity_id,
                revision_id: serde_json::from_value(serde_json::json!(id)).map_err(persistence)?,
                number: u64::try_from(number).map_err(persistence)?,
            };
            let Ok(fact) =
                self.read_selected_fact(&claim.revision, &head, &UseScope::LongTerm, false)
            else {
                continue;
            };
            if fact.claim.change == ProposalKind::Conflict {
                let Some(target) = &fact.claim.supersedes else {
                    continue;
                };
                // A candidate against an obsolete/unreadable target is not a
                // current dispute. It must not bridge hidden facts or people.
                if !self
                    .head_revision(target.entity_id, &UseScope::LongTerm)
                    .is_ok_and(|r| r == *target)
                    || self.read_fact(target, &UseScope::LongTerm, false).is_err()
                {
                    continue;
                }
            }
            if output.items.len() >= limit as usize {
                output.truncated = true;
                break;
            }
            output.items.push(fact);
        }
        // Catch a correction made while the page was assembled. The consumer
        // separately binds POL/deletion epochs around the complete projection.
        for fact in &output.items {
            self.read_selected_fact(
                &fact.claim.revision,
                &fact.head_revision,
                &UseScope::LongTerm,
                false,
            )?;
        }
        Ok(output)
    }
    pub fn current_source_fact(
        &self,
        revision: &RevisionRef,
        at: &TimeMark,
    ) -> Result<FactView, MemoryError> {
        at.validate().map_err(|_| MemoryError::Invalid)?;
        let fact = self.read_fact(revision, &UseScope::LongTerm, false)?;
        let rows=self.reader.query(|c|c.query_map("SELECT revision_id FROM mem_claim_revisions WHERE claim_id=?1 AND known_from_ms<=?2 AND (known_until_ms IS NULL OR known_until_ms>?2) AND (valid_from_ms IS NULL OR (valid_from_ms<=?2 AND (valid_until_ms IS NULL OR valid_until_ms>?2))) ORDER BY valid_from_ms DESC,known_from_ms DESC,number DESC LIMIT 1",rusqlite::params![revision.entity_id.to_string(),at.utc.timestamp_millis()],|r|r.get::<_,String>(0))).map_err(persistence)?;
        if rows.first() != Some(&revision.revision_id.to_string()) {
            return Err(MemoryError::Unavailable);
        }
        if fact.claim.change == ProposalKind::Conflict {
            let target = fact.claim.supersedes.as_ref().ok_or(MemoryError::Invalid)?;
            if !self
                .head_revision(target.entity_id, &UseScope::LongTerm)
                .is_ok_and(|r| r == *target)
                || self.read_fact(target, &UseScope::LongTerm, false).is_err()
            {
                return Err(MemoryError::Unavailable);
            }
        }
        self.read_selected_fact(revision, &fact.head_revision, &UseScope::LongTerm, false)
    }
}
