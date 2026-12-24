//! Full source lifecycle composition. Reindex rechecks retained evidence and
//! withdraws semantic processing ACKs; it does not pretend to rerun a parser.
use super::*;
use memoweave_domain::ports::*;
use serde::{Deserialize, Serialize};
pub type SourceLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
pub fn reassessment_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 5,
        tables: &["ing_reassessment_ops"],
        sql: "CREATE TABLE ing_reassessment_ops(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,snapshots_json TEXT NOT NULL);",
    }
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    source: SourceRef,
    revision: RevisionRef,
    content_sha256: String,
    canonical_group: String,
    availability: SourceAvailability,
    representation_sha256: Option<String>,
    processing_before: ProcessingState,
}
pub struct SourceLifecyclePort {
    sources: Arc<SourceStore>,
    gate: SourceLifecycleGate,
    serial: Mutex<()>,
}
impl SourceLifecyclePort {
    pub fn new(sources: Arc<SourceStore>, gate: SourceLifecycleGate) -> Self {
        Self {
            sources,
            gate,
            serial: Mutex::new(()),
        }
    }
    fn ready(&self) -> bool {
        self.sources.lifecycle_enabled&&self.sources.reader.query(|db|db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='ing_reassessment_ops'",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1)
    }
    fn check(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if !self.ready()
            || !(self.gate)(c)
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.scope.epochs.validate().is_err()
            || c.targets.iter().any(|s| {
                s.validate().is_err()
                    || !c.scope.allowed_sources.contains(s)
                    || !match self.sources.lifecycle_identity(s) {
                        Ok(i) => i.use_scope == UseScope::LongTerm,
                        Err(IngestionError::Unavailable(UnavailableReason::NotCollected)) => {
                            matches!(c.action, LifecycleAction::Delete | LifecycleAction::Exclude)
                        }
                        _ => false,
                    }
            })
        {
            Err(error(c))
        } else {
            Ok(())
        }
    }
    fn reassess(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        if c.artifacts != LifecycleArtifacts::AllArtifacts {
            return Err(error(c));
        }
        let input_hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(c).map_err(|_| error(c))?)
        );
        let prior = self
            .sources
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT input_hash FROM ing_reassessment_ops WHERE operation_id=?1",
                    [c.operation_id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| error(c))?;
        if let Some(hash) = prior.first() {
            if hash != &input_hash {
                return Err(error(c));
            }
            self.check(c)?;
            return Ok(receipt(c, 0));
        }
        let mut snapshots = Vec::new();
        for source in &c.targets {
            if !(self.gate)(c) {
                return Err(error(c));
            }
            let record = self
                .sources
                .current(source, &UseScope::LongTerm)
                .map_err(|_| error(c))?;
            let view = self
                .sources
                .view(source, &UseScope::LongTerm)
                .map_err(|_| error(c))?;
            let identity = self
                .sources
                .lifecycle_identity(source)
                .map_err(|_| error(c))?;
            let bytes = Zeroizing::new(serde_json::to_vec(&view).map_err(|_| error(c))?);
            snapshots.push(Snapshot {
                source: source.clone(),
                revision: record.revision,
                content_sha256: record.content_sha256,
                canonical_group: identity.canonical_group,
                availability: record.availability,
                representation_sha256: Some(format!("{:x}", Sha256::digest(bytes.as_slice()))),
                processing_before: record.processing,
            });
        }
        // A retained derived source also loses its old processing ACK. Only
        // metadata is needed here; this grants no read of its private body.
        let affected = self
            .sources
            .affected_evidence(&c.targets)
            .map_err(|_| error(c))?;
        let ids = affected
            .revision_ids()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let raw=self.sources.reader.query(|db|db.query_map("SELECT current_json FROM ing_sources WHERE json_extract(current_json,'$.revision.revision_id') IN (SELECT value FROM json_each(?1)) LIMIT 10001",[serde_json::to_string(&ids).unwrap()],|r|r.get::<_,String>(0))).map_err(|_|error(c))?;
        if raw.len() > 10000 {
            return Err(error(c));
        }
        let mut seen = snapshots
            .iter()
            .map(|s| s.source.idempotency_key())
            .collect::<std::collections::BTreeSet<_>>();
        for raw in raw {
            if !(self.gate)(c) {
                return Err(error(c));
            }
            let record: SourceRecord = serde_json::from_str(&raw).map_err(|_| error(c))?;
            if !seen.insert(record.source.idempotency_key()) {
                continue;
            }
            if record.use_scope != UseScope::LongTerm || record.lifecycle != SourceLifecycle::Active
            {
                return Err(error(c));
            }
            let identity = self
                .sources
                .lifecycle_identity(&record.source)
                .map_err(|_| error(c))?;
            snapshots.push(Snapshot {
                source: record.source,
                revision: record.revision,
                content_sha256: record.content_sha256,
                canonical_group: identity.canonical_group,
                availability: record.availability,
                representation_sha256: None,
                processing_before: record.processing,
            });
        }
        if snapshots.len() > 10000 {
            return Err(error(c));
        }
        let _write = self.sources.writes.lock().map_err(|_| error(c))?;
        let spec = CommandSpec {
            idempotency_key: format!("ing:reassess:{}", c.operation_id),
            input_hash: input_hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.sources.writer.command(&spec,||if (self.gate)(c){Ok(())}else{Err(StorageError::Rejected("source_reassessment_revoked".into()))},|tx|{
            for snapshot in &snapshots{
                let raw=tx.query_row("SELECT current_json FROM ing_sources WHERE source_key=?1",[snapshot.source.idempotency_key()],|r|r.get::<_,String>(0))?;
                let mut current:SourceRecord=serde_json::from_str(&raw).map_err(|_|StorageError::Conflict)?;
                if current.revision!=snapshot.revision||current.content_sha256!=snapshot.content_sha256||current.lifecycle!=SourceLifecycle::Active{return Err(StorageError::Conflict);}
                // The source's immutable representation remains evidence. Its
                // previous understanding ACK cannot survive reassessment.
                if matches!(current.processing,ProcessingState::Parsed|ProcessingState::PartiallyParsed|ProcessingState::Understood){current.processing=ProcessingState::MemoryPending;}
                tx.execute("UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",[serde_json::to_string(&current).map_err(|_|StorageError::Conflict)?,snapshot.source.idempotency_key()])?;
            }
            tx.execute("INSERT INTO ing_reassessment_ops VALUES(?1,?2,?3)",[c.operation_id.to_string(),input_hash,serde_json::to_string(&snapshots).map_err(|_|StorageError::Conflict)?])?;
            tx.emit("source.reassessment.pending",json!({"operation_id":c.operation_id,"sources":snapshots.len(),"parser_rerun":false,"semantic_adoption":false}))?;Ok(json!(true))
        }).map_err(|_|error(c))?;
        self.check(c)?;
        Ok(receipt(c, 0))
    }
}
impl LifecycleParticipant for SourceLifecyclePort {
    fn module_id(&self) -> &'static str {
        "ING"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let r = self.ready();
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: r,
            invalidate: r,
            cleanup: r,
            export: r,
            reassess: r,
            binary_only: r,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let rows = self.sources.inspect(c)?;
        self.check(c)?;
        Ok(rows)
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check(c)?;
        if c.artifacts != LifecycleArtifacts::AllArtifacts {
            return Err(error(c));
        }
        let page = self.sources.export(c, after, limit)?;
        self.check(c)?;
        Ok(page)
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check(c)?;
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(c).map_err(|_| error(c))?)
        );
        let prior=self.sources.reader.query(|db|db.query_map("SELECT input_hash FROM ing_reassessment_ops WHERE operation_id=?1 UNION ALL SELECT request_hash FROM ing_lifecycle_ops WHERE operation_id=?1",[c.operation_id.to_string()],|r|r.get::<_,String>(0))).map_err(|_|error(c))?;
        if prior.iter().any(|p| p != &hash) {
            return Err(error(c));
        }
        if matches!(c.action, LifecycleAction::Reindex) {
            return self.reassess(c);
        }
        if !matches!(c.action, LifecycleAction::Delete | LifecycleAction::Exclude) {
            return Err(error(c));
        }
        let remaining = self
            .sources
            .cleanup_lifecycle_checked(c, &|c| self.check(c).is_ok())
            .map_err(|_| error(c))?;
        self.check(c)?;
        Ok(receipt(c, remaining))
    }
}
fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "source.lifecycle.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}
fn receipt(c: &LifecycleCommand, remaining: u64) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "ING".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining,
        complete: remaining == 0,
    }
}
