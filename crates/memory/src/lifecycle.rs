//! Module-local invalidation port; physical cleanup remains pending until actually performed.
use crate::repository::command;
use crate::*;
use memoweave_domain::ports::*;
use memoweave_domain::*;
use memoweave_storage::Migration;
use serde_json::json;
use std::collections::BTreeSet;
#[path = "reassessment.rs"]
mod reassessment;
pub use reassessment::reassessment_migration;
#[path = "lifecycle_cleanup.rs"]
mod cleanup;
pub use cleanup::cleanup_migration;

pub fn lifecycle_migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 2,
        tables: &["mem_source_denials", "mem_lifecycle_ops"],
        sql: "CREATE TABLE mem_source_denials(source_key TEXT PRIMARY KEY,operation_id TEXT NOT NULL,action TEXT NOT NULL); CREATE TABLE mem_lifecycle_ops(operation_id TEXT PRIMARY KEY,request_hash TEXT NOT NULL,action TEXT NOT NULL);",
    }
}
impl LifecycleParticipant for MemoryRepository {
    fn module_id(&self) -> &'static str {
        "MEM"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let enabled=self.reader.query(|c|c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='mem_lifecycle_removed'",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1);
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: enabled,
            invalidate: true,
            cleanup: enabled,
            export: true,
            reassess: enabled && self.lifecycle_gate.is_some() && self.reassessment_ready(),
            binary_only: false,
        }
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check_lifecycle(c)?;
        let error = || DomainError {
            code: ErrorCode::NotAuthorized,
            message_key: "memory.portable.scope".into(),
            retryable: false,
            trace_id: c.operation_id,
            field: None,
        };
        if !matches!(c.action, LifecycleAction::Export)
            || limit == 0
            || limit > 128
            || c.scope.epochs.validate().is_err()
            || c.targets
                .iter()
                .any(|s| !c.scope.allowed_sources.contains(s))
        {
            return Err(error());
        }
        let cursor = after.unwrap_or("");
        if cursor.len() > 66 {
            return Err(error());
        }
        let keys = c
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        if let Some(cursor) = cursor.strip_prefix("e:") {
            let rows=self.reader.query(|db|db.query_map("SELECT h.revision_json FROM mem_entity_history h WHERE json_extract(h.revision_json,'$.revision.revision_id')>?1 AND EXISTS (SELECT 1 FROM mem_claim_revisions r JOIN mem_dependencies d ON d.claim_id=r.claim_id AND d.number=r.number WHERE (r.subject_id=h.entity_id OR r.project_id=h.entity_id) AND d.source_key IN (SELECT value FROM json_each(?2)) AND NOT EXISTS (SELECT 1 FROM mem_dependencies x WHERE x.claim_id=r.claim_id AND x.number=r.number AND x.source_key NOT IN (SELECT value FROM json_each(?2)))) ORDER BY json_extract(h.revision_json,'$.revision.revision_id') LIMIT ?3",rusqlite::params![cursor,serde_json::to_string(&keys).unwrap(),limit],|r|r.get::<_,String>(0))).map_err(|_|error())?;
            let mut objects = Vec::new();
            let mut last = None;
            for raw in &rows {
                let record: EntityRevision = serde_json::from_str(raw).map_err(|_| error())?;
                if !(self.catalog_gate)(&record.entity) {
                    return Err(error());
                }
                let support=self.reader.query(|db|db.query_map("SELECT revision_json,witnesses_json FROM mem_claim_revisions WHERE subject_id=?1 OR project_id=?1 LIMIT 10001",[record.entity.id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(|_|error())?;
                if support.len() > 10000 {
                    return Err(error());
                }
                let mut entity_sources = None;
                for (raw, witnesses) in support {
                    let claim: ClaimRevision = serde_json::from_str(&raw).map_err(|_| error())?;
                    let witnesses: Vec<FieldWitness> =
                        serde_json::from_str(&witnesses).map_err(|_| error())?;
                    if !claim.body.evidence.is_empty()
                        && claim
                            .body
                            .evidence
                            .iter()
                            .all(|e| c.targets.contains(&e.source))
                        && self.source_support(&claim.body, &witnesses, false)
                        && self.reassessment_allows(&claim.revision)
                    {
                        entity_sources =
                            Some(claim.body.evidence.into_iter().map(|e| e.source).collect());
                        break;
                    }
                }
                let entity_sources = entity_sources.ok_or_else(error)?;
                last = Some(format!("e:{}", record.revision.revision_id));
                objects.push(PortableObject {
                    module_id: "MEM".into(),
                    kind: PortableKind::Entity,
                    revision: record.revision.clone(),
                    sources: entity_sources,
                    related_entities: record
                        .entity
                        .scope_project
                        .into_iter()
                        .chain(record.entity.redirected_to)
                        .collect(),
                    body: serde_json::to_value(record).map_err(|_| error())?,
                });
            }
            return Ok(PortablePage {
                objects,
                next: if rows.len() == limit as usize {
                    last
                } else {
                    None
                },
            });
        }
        let rows=self.reader.query(|db|db.query_map("SELECT DISTINCT r.revision_json,r.witnesses_json,r.known_until_json FROM mem_claim_revisions r JOIN mem_dependencies d ON d.claim_id=r.claim_id AND d.number=r.number WHERE d.source_key IN (SELECT value FROM json_each(?1)) AND r.revision_id>?2 ORDER BY r.revision_id LIMIT ?3",rusqlite::params![serde_json::to_string(&keys).unwrap(),cursor,limit],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?)))).map_err(|_|error())?;
        let mut objects = Vec::new();
        let mut last = None;
        for (raw, witnesses, until) in &rows {
            let mut claim: ClaimRevision = serde_json::from_str(raw).map_err(|_| error())?;
            last = Some(claim.revision.revision_id.to_string());
            if !self.reassessment_allows(&claim.revision) {
                continue;
            }
            let witnesses: Vec<FieldWitness> =
                serde_json::from_str(witnesses).map_err(|_| error())?;
            claim.known_until = until
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|_| error())?;
            if matches!(
                claim.body.use_scope,
                memoweave_policy::UseScope::RunOnly { .. }
            ) || claim
                .body
                .evidence
                .iter()
                .any(|e| !c.targets.contains(&e.source))
                || !self.source_support(&claim.body, &witnesses, false)
            {
                return Err(error());
            }
            let sources = claim
                .body
                .evidence
                .iter()
                .map(|e| e.source.clone())
                .collect();
            let related = claim
                .body
                .subject
                .into_iter()
                .chain(claim.body.project)
                .collect();
            objects.push(PortableObject {
                module_id: "MEM".into(),
                kind: PortableKind::Claim,
                revision: claim.revision.clone(),
                sources,
                related_entities: related,
                body: serde_json::to_value(&claim).map_err(|_| error())?,
            });
        }
        Ok(PortablePage {
            objects,
            next: if rows.len() == limit as usize {
                last
            } else {
                Some("e:".into())
            },
        })
    }
    fn inspect(&self, request: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check_lifecycle(request)?;
        self.inspect_cleanup(request)
    }
    fn apply(&self, request: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check_lifecycle(request)?;
        if matches!(request.action, LifecycleAction::Export) {
            return Err(reassessment::error(request));
        }
        let _serial = self
            .lifecycle_serial
            .lock()
            .map_err(|_| reassessment::error(request))?;
        let error = |code, message: &str| DomainError {
            code,
            message_key: message.into(),
            retryable: false,
            trace_id: request.operation_id,
            field: None,
        };
        if request.artifacts == LifecycleArtifacts::BinaryOnly {
            return Err(error(
                ErrorCode::Unsupported,
                "memory.lifecycle.binary_only",
            ));
        }
        if request.targets.len() > 10000
            || request.scope.epochs.validate().is_err()
            || request
                .targets
                .iter()
                .any(|target| !request.scope.allowed_sources.contains(target))
        {
            return Err(error(ErrorCode::NotAuthorized, "memory.lifecycle.scope"));
        }
        let blocks = matches!(
            request.action,
            LifecycleAction::Delete | LifecycleAction::Exclude
        );
        let raw = serde_json::to_string(request)
            .map_err(|_| error(ErrorCode::InvalidInput, "memory.lifecycle.request"))?;
        let spec = command(
            format!("mem:lifecycle:{}", request.operation_id),
            &raw,
            request.scope.epochs.clone(),
            vec![],
        );
        self.writer.command(&spec,||self.check_lifecycle(request).map_err(|_|memoweave_storage::StorageError::Rejected("memory-lifecycle-authority".into())),|tx|{
            let action=serde_json::to_string(&request.action).unwrap();
            tx.execute("INSERT INTO mem_lifecycle_ops VALUES(?1,?2,?3)",[request.operation_id.to_string(),spec.input_hash.clone(),action.clone()])?;
            if blocks {for target in &request.targets {tx.execute("INSERT INTO mem_source_denials VALUES(?1,?2,?3) ON CONFLICT(source_key) DO UPDATE SET operation_id=excluded.operation_id,action=excluded.action",[target.idempotency_key(),request.operation_id.to_string(),action.clone()])?;}}
            tx.emit("memory.lifecycle.requested",json!({"operation_id":request.operation_id}))?;Ok(json!({"accepted":true}))
        }).map_err(|_|error(ErrorCode::Conflict,"memory.lifecycle.persist"))?;
        if blocks {
            self.denied_sources
                .write()
                .map_err(|_| error(ErrorCode::Internal, "memory.lifecycle.state"))?
                .extend(request.targets.iter().map(SourceRef::idempotency_key));
            self.cleanup_import_jobs(request)?;
        }
        if matches!(request.action, LifecycleAction::Reindex) {
            return self.reassess_claims(request);
        }
        let mut affected = BTreeSet::new();
        for target in &request.targets {
            let rows = self
                .reader
                .query(|c| {
                    c.query_map(
                        "SELECT claim_id,number FROM mem_dependencies WHERE source_key=?1",
                        [target.idempotency_key()],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                    )
                })
                .map_err(|_| error(ErrorCode::Internal, "memory.lifecycle.dependencies"))?;
            affected.extend(rows);
        }
        let remaining = if blocks && self.capabilities().cleanup {
            self.cleanup_claims(request)?
        } else if matches!(request.action, LifecycleAction::Exclude) {
            0
        } else {
            affected.len() as u64
        };
        Ok(LifecycleReceipt {
            module_id: "MEM".into(),
            operation_id: request.operation_id,
            applied_epochs: request.scope.epochs.clone(),
            remaining,
            complete: remaining == 0,
        })
    }
}
