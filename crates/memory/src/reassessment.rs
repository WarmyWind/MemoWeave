//! Revalidate native proofs without rewriting user assertions or rule history.
use super::*;
use crate::repository::StoredRevision;
use memoweave_storage::{CommandSpec, StorageError};
use sha2::{Digest, Sha256};

pub fn reassessment_migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 5,
        tables: &["mem_revision_reassessments", "mem_reassessment_operations"],
        sql: "CREATE TABLE mem_revision_reassessments(revision_id TEXT PRIMARY KEY,body_hash TEXT NOT NULL,usable INTEGER NOT NULL,operation_id TEXT NOT NULL,policy_epoch INTEGER NOT NULL,deletion_epoch INTEGER NOT NULL); CREATE TABLE mem_reassessment_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL);",
    }
}
pub(super) fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "memory.reassessment.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}
fn digest(value: &impl serde::Serialize) -> Result<String, serde_json::Error> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn fingerprint(row: &StoredRevision) -> Result<String, serde_json::Error> {
    digest(&(
        &row.claim.revision,
        &row.claim.body,
        &row.claim.field_states,
        &row.witnesses,
    ))
}
impl MemoryRepository {
    pub(super) fn reassessment_ready(&self) -> bool {
        self.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('mem_revision_reassessments','mem_reassessment_operations')",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==2)
    }
    pub(crate) fn reassessment_allows(&self, revision: &RevisionRef) -> bool {
        let schema=self.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('mem_revision_reassessments','mem_reassessment_operations')",[],|r|r.get::<_,i64>(0)));
        match schema {
            Ok(0)=>true,
            Ok(2)=>self.reader.query(|db|db.query_row("SELECT NOT EXISTS(SELECT 1 FROM mem_revision_reassessments WHERE revision_id=?1 AND usable=0)",[revision.revision_id.to_string()],|r|r.get(0))).unwrap_or(false),
            _=>false,
        }
    }
    pub(crate) fn check_lifecycle(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
            || self.lifecycle_gate.as_ref().is_some_and(|g| !g(c))
            || matches!(c.action, LifecycleAction::Reindex)
                && (self.lifecycle_gate.is_none() || !self.reassessment_ready())
        {
            return Err(error(c));
        }
        Ok(())
    }
    fn current_proofs(&self, row: &StoredRevision) -> bool {
        self.source_support(&row.claim.body, &row.witnesses, true)
            && row
                .claim
                .body
                .evidence
                .iter()
                .chain(row.witnesses.iter().map(|w| &w.evidence))
                .all(|e| {
                    self.evidence
                        .resolve(e, &row.claim.body.use_scope)
                        .is_ok_and(|r| r.current_revision == e.source_revision)
                })
    }
    pub(super) fn reassess_claims(
        &self,
        c: &LifecycleCommand,
    ) -> Result<LifecycleReceipt, DomainError> {
        self.check_lifecycle(c)?;
        let hash = digest(c).map_err(|_| error(c))?;
        let old = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT input_hash FROM mem_reassessment_operations WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| error(c))?;
        if let Some(prior) = old.first() {
            if prior != &hash {
                return Err(error(c));
            }
            self.check_lifecycle(c)?;
            return Ok(receipt(c));
        }
        let rows = self.cleanup_rows(c)?;
        if rows.len() > 10000
            || rows
                .iter()
                .any(|r| r.claim.body.use_scope != memoweave_policy::UseScope::LongTerm)
        {
            return Err(error(c));
        }
        let checks = rows
            .iter()
            .map(|row| {
                Ok((
                    fingerprint(row).map_err(|_| error(c))?,
                    self.current_proofs(row),
                ))
            })
            .collect::<Result<Vec<_>, DomainError>>()?;
        let validate = || {
            self.check_lifecycle(c)
                .map_err(|_| StorageError::Rejected("memory-reassessment-authority".into()))?;
            if rows
                .iter()
                .zip(&checks)
                .all(|(row, (_, usable))| self.current_proofs(row) == *usable)
            {
                Ok(())
            } else {
                Err(StorageError::Rejected(
                    "memory-reassessment-proof-changed".into(),
                ))
            }
        };
        self.writer.command(&CommandSpec{idempotency_key:format!("mem:reassessment:{}",c.operation_id),input_hash:hash.clone(),epochs:c.scope.epochs.clone(),compare_and_swap:vec![]},validate,|tx|{
            for (row,(body_hash,usable)) in rows.iter().zip(&checks) {
                let (raw,witnesses)=tx.query_row("SELECT revision_json,witnesses_json FROM mem_claim_revisions WHERE revision_id=?1",[row.claim.revision.revision_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?;
                let stored=StoredRevision{claim:serde_json::from_str(&raw).map_err(|_|StorageError::Conflict)?,witnesses:serde_json::from_str(&witnesses).map_err(|_|StorageError::Conflict)?,operation:None};
                if fingerprint(&stored).map_err(|_|StorageError::Conflict)? != *body_hash {return Err(StorageError::Conflict);}
                tx.execute("INSERT INTO mem_revision_reassessments VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(revision_id) DO UPDATE SET body_hash=excluded.body_hash,usable=excluded.usable,operation_id=excluded.operation_id,policy_epoch=excluded.policy_epoch,deletion_epoch=excluded.deletion_epoch",rusqlite::params![row.claim.revision.revision_id.to_string(),body_hash,usable,c.operation_id.to_string(),c.scope.epochs.policy as i64,c.scope.epochs.deletion as i64])?;
            }
            tx.execute("INSERT INTO mem_reassessment_operations VALUES(?1,?2)",[c.operation_id.to_string(),hash.clone()])?;
            tx.emit("memory.reassessment.completed",json!({"operation":c.operation_id,"checked":rows.len(),"withdrawn":checks.iter().filter(|(_,valid)|!valid).count()}))?;Ok(json!(true))
        }).map_err(|_|error(c))?;
        self.check_lifecycle(c)?;
        Ok(receipt(c))
    }
}
fn receipt(c: &LifecycleCommand) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "MEM".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining: 0,
        complete: true,
    }
}
