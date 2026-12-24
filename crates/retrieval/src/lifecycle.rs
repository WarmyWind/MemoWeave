use crate::{RetrievalError, fulltext::FulltextIndex, semantic::SemanticIndex};
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::DependentTextImpact;
use memoweave_storage::{CommandSpec, Migration, StorageError};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
pub type RetrievalLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
pub fn lifecycle_migration() -> Migration {
    Migration {
        owner: "RET",
        version: 3,
        tables: &["ret_lifecycle_operations"],
        sql: "CREATE TABLE ret_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,complete INTEGER NOT NULL);",
    }
}

pub fn text_expiry_migration() -> Migration {
    Migration {
        owner: "RET",
        version: 5,
        tables: &[],
        sql: "CREATE INDEX ret_semantic_source ON ret_semantic_documents(json_extract(metadata_json,'$.reference.source.device_id'),json_extract(metadata_json,'$.reference.source.stream_id'),json_extract(metadata_json,'$.reference.source.sequence'));",
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct TextProjectionExpiry {
    pub lexical_documents: u64,
    pub semantic_documents: u64,
    pub affected_generations: u64,
}

pub(crate) fn expiry_command(
    owner: &str,
    source: &SourceRef,
    deadline_ms: i64,
    epochs: Epochs,
) -> CommandSpec {
    let identity = source.idempotency_key();
    CommandSpec {
        input_hash: format!("{:x}", Sha256::digest(format!("{identity}:{deadline_ms}"))),
        idempotency_key: format!("ret:expire-{owner}:{identity}:{deadline_ms}"),
        epochs,
        compare_and_swap: vec![],
    }
}

pub(crate) fn require_due(due: &dyn Fn() -> bool) -> Result<(), StorageError> {
    if due() {
        Ok(())
    } else {
        Err(StorageError::Rejected("ret-text-expiry-not-current".into()))
    }
}
pub struct RetrievalLifecycle {
    lexical: Arc<FulltextIndex>,
    semantic: Arc<SemanticIndex>,
    gate: Option<RetrievalLifecycleGate>,
    serial: Mutex<()>,
}
impl RetrievalLifecycle {
    pub fn new(lexical: Arc<FulltextIndex>, semantic: Arc<SemanticIndex>) -> Self {
        Self {
            lexical,
            semantic,
            gate: None,
            serial: Mutex::new(()),
        }
    }
    pub fn with_authority(mut self, gate: RetrievalLifecycleGate) -> Self {
        self.gate = Some(gate);
        self
    }
    /// Root supplies the live retention proof for this exact elapsed deadline,
    /// after ING has cleared the source's text representations.
    pub fn expire_text_if_due(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<TextProjectionExpiry, RetrievalError> {
        source.validate().map_err(|_| RetrievalError::Invalid)?;
        epochs.validate().map_err(|_| RetrievalError::Invalid)?;
        if deadline_ms <= 0 || !due() {
            return Err(RetrievalError::Unavailable);
        }
        let _serial = self
            .serial
            .lock()
            .map_err(|_| RetrievalError::Persistence)?;
        let lexical_documents =
            self.lexical
                .expire_source_text(source, deadline_ms, epochs.clone(), &due)?;
        let (semantic_documents, affected_generations) =
            self.semantic
                .expire_source_text(source, deadline_ms, epochs, &due)?;
        Ok(TextProjectionExpiry {
            lexical_documents,
            semantic_documents,
            affected_generations,
        })
    }

    /// The affected revisions and text kinds come from ING's committed expiry
    /// receipt for this parent and deadline. Each write rechecks Root authority.
    pub fn expire_dependent_text_if_due(
        &self,
        parent: &SourceRef,
        deadline_ms: i64,
        affected: &[DependentTextImpact],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<TextProjectionExpiry, RetrievalError> {
        parent.validate().map_err(|_| RetrievalError::Invalid)?;
        epochs.validate().map_err(|_| RetrievalError::Invalid)?;
        if affected.len() > 10_000
            || affected.iter().any(|item| {
                item.source.validate().is_err()
                    || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                    || (!item.transcript && !item.excerpt)
            })
        {
            return Err(RetrievalError::Invalid);
        }
        if deadline_ms <= 0 || !due() {
            return Err(RetrievalError::Unavailable);
        }
        if affected.is_empty() {
            return Ok(TextProjectionExpiry {
                lexical_documents: 0,
                semantic_documents: 0,
                affected_generations: 0,
            });
        }
        let _serial = self
            .serial
            .lock()
            .map_err(|_| RetrievalError::Persistence)?;
        let input_hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(parent, deadline_ms, affected))
                    .map_err(|_| RetrievalError::Invalid)?
            )
        );
        let mut lexical = expiry_command("dependent-lexical", parent, deadline_ms, epochs.clone());
        let mut semantic = expiry_command("dependent-semantic", parent, deadline_ms, epochs);
        lexical.input_hash.clone_from(&input_hash);
        semantic.input_hash = input_hash;
        let lexical_documents = self
            .lexical
            .expire_dependent_text(&lexical, affected, &due)?;
        let (semantic_documents, affected_generations) = self
            .semantic
            .expire_dependent_text(&semantic, affected, &due)?;
        Ok(TextProjectionExpiry {
            lexical_documents,
            semantic_documents,
            affected_generations,
        })
    }

    fn check(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if c.artifacts != LifecycleArtifacts::AllArtifacts
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
            || self.gate.as_ref().is_some_and(|g| !g(c))
            || matches!(c.action, LifecycleAction::Reindex) && self.gate.is_none()
        {
            return Err(error(c));
        }
        if matches!(c.action, LifecycleAction::Reindex | LifecycleAction::Export)
            && c.targets.iter().any(|s| {
                !self
                    .lexical
                    .lifecycle_sources()
                    .lifecycle_identity(s)
                    .is_ok_and(|i| i.use_scope == memoweave_policy::UseScope::LongTerm)
            })
        {
            return Err(error(c));
        }
        Ok(())
    }
}
fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::Internal,
        message_key: "retrieval.lifecycle".into(),
        retryable: true,
        trace_id: c.operation_id,
        field: None,
    }
}
impl LifecycleParticipant for RetrievalLifecycle {
    fn module_id(&self) -> &'static str {
        "RET"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let ready = self.lexical.lifecycle_ready()
            && self.semantic.lifecycle_ready()
            && Arc::ptr_eq(
                self.lexical.lifecycle_sources(),
                self.semantic.lifecycle_sources(),
            );
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: ready,
            invalidate: ready,
            cleanup: ready,
            export: ready,
            reassess: ready && self.gate.is_some() && self.lexical.lifecycle_journal_ready(),
            binary_only: false,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let mut rows = self.lexical.lifecycle_inspect(c).map_err(|_| error(c))?;
        rows.extend(self.semantic.lifecycle_inspect(c).map_err(|_| error(c))?);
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
        let refused = || DomainError {
            code: ErrorCode::NotAuthorized,
            message_key: "retrieval.portable.excluded".into(),
            retryable: false,
            trace_id: c.operation_id,
            field: None,
        };
        if !matches!(c.action, LifecycleAction::Export)
            || after.is_some()
            || !(1..=128).contains(&limit)
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| !c.scope.allowed_sources.contains(s))
        {
            return Err(refused());
        }
        self.lexical
            .check_portable_exclusion(c)
            .map_err(|_| refused())?;
        self.check(c)?;
        // Restore rebuilds indexes from authorized source/business DTOs. No
        // model-dependent vectors, exact-term caches or index config leaves.
        Ok(PortablePage {
            objects: vec![],
            next: None,
        })
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check(c)?;
        if !matches!(
            c.action,
            LifecycleAction::Delete | LifecycleAction::Exclude | LifecycleAction::Reindex
        ) {
            return Err(error(c));
        }
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let gate = || self.check(c).is_ok();
        // Record exact identity before cache invalidation. A conflicting replay
        // must not clear a different run's temporary projections.
        let journal = self.lexical.lifecycle_journal_ready();
        if matches!(c.action, LifecycleAction::Reindex) && !journal {
            return Err(error(c));
        }
        if journal
            && self
                .lexical
                .lifecycle_record(c, false, &gate)
                .map_err(|_| error(c))?
        {
            return Ok(receipt(c));
        }
        self.lexical
            .lifecycle_clean_checked(c, &gate)
            .map_err(|_| error(c))?;
        self.semantic
            .lifecycle_clean_checked(c, &gate)
            .map_err(|_| error(c))?;
        if journal {
            self.lexical
                .lifecycle_record(c, true, &gate)
                .map_err(|_| error(c))?;
        }
        self.check(c)?;
        Ok(receipt(c))
    }
}
fn receipt(c: &LifecycleCommand) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "RET".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining: 0,
        complete: true,
    }
}
