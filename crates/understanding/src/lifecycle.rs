//! UND owns cleanup and portable projections; Root owns current authorization.
use crate::{
    UnderstandingError,
    context::ContextTracker,
    episodes::{TopicBinding, verify_topic},
    outcomes::OutcomeStore,
    work_threads::EpisodeStore,
};
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::{DependentTextImpact, EvidenceLocator, EvidenceRef, EvidenceResolver};
use memoweave_storage::{CommandSpec, Migration, ReadView, StorageError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
#[path = "understanding_portable.rs"]
pub(crate) mod portable;
pub type UnderstandingLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
pub fn lifecycle_migration() -> Migration {
    Migration {
        owner: "UND",
        version: 4,
        tables: &[
            "und_source_denials",
            "und_lifecycle_operations",
            "und_portable_revisions",
        ],
        sql: "CREATE TABLE und_source_denials(source_key TEXT PRIMARY KEY); CREATE TABLE und_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,complete INTEGER NOT NULL); CREATE TABLE und_portable_revisions(entity_id TEXT NOT NULL,kind TEXT NOT NULL,number INTEGER NOT NULL,revision_id TEXT NOT NULL UNIQUE,body_hash TEXT NOT NULL,dependencies_json TEXT NOT NULL,PRIMARY KEY(entity_id,kind,number));",
    }
}
pub(crate) fn references_allowed(reader: &ReadView, refs: &[&EvidenceRef]) -> bool {
    let tables = reader.query(|db| db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('und_source_denials','und_lifecycle_operations','und_portable_revisions')", [], |r| r.get::<_, i64>(0)));
    match tables {
        Ok(0) => true,
        Ok(3) => refs.iter().all(|e| {
            reader
                .query(|db| {
                    db.query_row(
                        "SELECT COUNT(*) FROM und_source_denials WHERE source_key=?1",
                        [e.source.idempotency_key()],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .is_ok_and(|n| n == 0)
        }),
        _ => false,
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PortableDraft {
    pub id: EntityId,
    pub kind: PortableKind,
    pub dependencies: Vec<EvidenceRef>,
    pub related: Vec<EntityId>,
    pub body: serde_json::Value,
}
pub struct UnderstandingLifecycle {
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    context: Arc<ContextTracker>,
    gate: Option<UnderstandingLifecycleGate>,
    serial: Mutex<()>,
}
impl UnderstandingLifecycle {
    pub fn new(
        episodes: Arc<EpisodeStore>,
        outcomes: Arc<OutcomeStore>,
        context: Arc<ContextTracker>,
    ) -> Self {
        Self {
            episodes,
            outcomes,
            context,
            gate: None,
            serial: Mutex::new(()),
        }
    }
    pub fn with_authority(mut self, gate: UnderstandingLifecycleGate) -> Self {
        self.gate = Some(gate);
        self
    }
    fn ready(&self) -> bool {
        self.gate.is_some() && self.episodes.lifecycle_ready() && self.episodes.reader.query(|db| db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('und_source_denials','und_lifecycle_operations','und_portable_revisions')", [], |r| r.get::<_, i64>(0))).is_ok_and(|n| n == 3)
    }

    /// Root passes the exact source/deadline pairs after ING has expired their
    /// representations. Each phase rechecks the live authority before commit.
    pub fn expire_text_if_due(
        &self,
        targets: &[(SourceRef, i64)],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        if targets.is_empty()
            || targets.len() > 128
            || epochs.validate().is_err()
            || targets
                .iter()
                .any(|(source, deadline)| source.validate().is_err() || *deadline <= 0)
        {
            return Err(UnderstandingError::Invalid);
        }
        let sources = targets
            .iter()
            .map(|(source, _)| source)
            .collect::<HashSet<_>>();
        if sources.len() != targets.len() {
            return Err(UnderstandingError::Invalid);
        }
        let mut entries = targets.to_vec();
        entries.sort_by_cached_key(|(source, _)| source.idempotency_key());
        let raw = serde_json::to_vec(&entries).map_err(|_| UnderstandingError::Persistence)?;
        let affected = |e: &EvidenceRef| {
            matches!(e.locator, EvidenceLocator::Text { .. }) && sources.contains(&e.source)
        };
        self.expire_matching_text("expire-text", raw, epochs, affected, due)
    }

    /// Process an exact batch of ING's parsed-revision receipts. The original
    /// sources and deadlines belong in the operation identity and authority.
    pub fn expire_dependent_text_if_due(
        &self,
        targets: &[(SourceRef, i64, &[DependentTextImpact])],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        if targets.is_empty()
            || targets.len() > 128
            || epochs.validate().is_err()
            || targets
                .iter()
                .map(|(_, _, items)| items.len())
                .sum::<usize>()
                > 10_000
            || targets.iter().any(|(source, deadline, items)| {
                source.validate().is_err()
                    || *deadline <= 0
                    || items.iter().any(|item| {
                        item.source.validate().is_err()
                            || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                            || (!item.transcript && !item.excerpt)
                    })
            })
        {
            return Err(UnderstandingError::Invalid);
        }
        let mut entries = targets.to_vec();
        entries.sort_by_cached_key(|(source, _, _)| source.idempotency_key());
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(UnderstandingError::Invalid);
        }
        let mut by_revision = HashMap::<_, Vec<_>>::new();
        for item in entries.iter().flat_map(|(_, _, items)| items.iter()) {
            by_revision
                .entry(item.revision.revision_id)
                .or_default()
                .push(item);
        }
        if by_revision.is_empty() {
            return if due() && self.ready() {
                Ok(())
            } else {
                Err(UnderstandingError::Unavailable)
            };
        }
        let raw = serde_json::to_vec(&entries).map_err(|_| UnderstandingError::Persistence)?;
        let affected = |e: &EvidenceRef| {
            by_revision
                .get(&e.source_revision.revision_id)
                .is_some_and(|items| items.iter().any(|item| item.matches_reference(e)))
        };
        self.expire_matching_text("expire-dependent-text", raw, epochs, affected, due)
    }

    fn expire_matching_text(
        &self,
        operation_kind: &str,
        raw: Vec<u8>,
        epochs: Epochs,
        affected: impl Fn(&EvidenceRef) -> bool,
        due: impl Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        let _serial = self
            .serial
            .lock()
            .map_err(|_| UnderstandingError::Persistence)?;
        if !due() || !self.ready() {
            return Err(UnderstandingError::Unavailable);
        }
        let hash = format!("{:x}", Sha256::digest(raw));
        let spec = |part| CommandSpec {
            idempotency_key: format!("und:{operation_kind}:{part}:{hash}"),
            input_hash: hash.clone(),
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        let operation = RunId::new();
        self.episodes.clean_matching(
            operation,
            &spec("episodes"),
            &affected,
            &|topic: &TopicBinding, scope| {
                let mut remaining = topic.clone();
                remaining.evidence.retain(|e| {
                    !affected(e)
                        && references_allowed(&self.episodes.reader, &[e])
                        && self
                            .episodes
                            .sources
                            .resolve(e, scope)
                            .is_ok_and(|r| r.current_revision == e.source_revision)
                });
                if verify_topic(&remaining, scope, &self.episodes.sources).is_ok()
                    && references_allowed(
                        &self.episodes.reader,
                        &remaining.evidence.iter().collect::<Vec<_>>(),
                    )
                {
                    Some(remaining)
                } else {
                    None
                }
            },
            &due,
        )?;
        self.outcomes.expire_matching(
            operation,
            &spec("events"),
            &spec("reviews"),
            &affected,
            &due,
        )?;
        self.clean_portable_matching(&spec("portable"), &affected, &due)?;
        if !due() {
            return Err(UnderstandingError::Unavailable);
        }
        self.episodes.discard_matching_runs(&affected)?;
        self.context.invalidate_matching(&affected)?;
        Ok(())
    }
    fn check(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if !self.ready()
            || !self.gate.as_ref().is_some_and(|g| g(c))
            || c.artifacts != LifecycleArtifacts::AllArtifacts
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
        {
            Err(error(c))
        } else {
            Ok(())
        }
    }
}
fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "understanding.lifecycle.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}
impl LifecycleParticipant for UnderstandingLifecycle {
    fn module_id(&self) -> &'static str {
        "UND"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let ready = self.ready();
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: ready,
            invalidate: ready,
            cleanup: ready,
            export: ready,
            reassess: ready,
            binary_only: false,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let mut rows = self.episodes.lifecycle_inspect(c).map_err(|_| error(c))?;
        rows.extend(self.outcomes.lifecycle_inspect(c).map_err(|_| error(c))?);
        self.check(c)?;
        Ok(rows)
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.export_page(c, after, limit)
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
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(c).map_err(|_| error(c))?)
        );
        let old = self.episodes.reader.query(|db| db.query_map("SELECT input_hash,complete FROM und_lifecycle_operations WHERE operation_id=?1", [c.operation_id.to_string()], |r| Ok((r.get::<_, String>(0)?,r.get::<_, bool>(1)?)))).map_err(|_| error(c))?;
        if let Some((prior, complete)) = old.first() {
            if prior != &hash {
                return Err(error(c));
            }
            if *complete {
                self.check(c)?;
                return Ok(receipt(c));
            }
        }
        self.context.invalidate_all().map_err(|_| error(c))?;
        let gate = self.gate.as_ref().unwrap();
        let spec = CommandSpec {
            idempotency_key: format!("und:lifecycle:restrict:{}", c.operation_id),
            input_hash: hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.episodes
            .writer
            .command(
                &spec,
                || {
                    if gate(c) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected(
                            "understanding_lifecycle_revoked".into(),
                        ))
                    }
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO und_lifecycle_operations VALUES(?1,?2,0)",
                        [c.operation_id.to_string(), hash.clone()],
                    )?;
                    if !matches!(c.action, LifecycleAction::Reindex) {
                        let analysis_table=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='und_import_analysis')",[],|r|r.get::<_,bool>(0))?;
                        for s in &c.targets {
                            tx.execute(
                                "INSERT OR IGNORE INTO und_source_denials VALUES(?1)",
                                [s.idempotency_key()],
                            )?;
                            if analysis_table {
                                tx.execute("DELETE FROM und_import_analysis WHERE source_key=?1",[s.idempotency_key()])?;
                            }
                        }
                    }
                    Ok(serde_json::json!(true))
                },
            )
            .map_err(|_| error(c))?;
        self.episodes
            .lifecycle_clean_checked(c, &**gate)
            .map_err(|_| error(c))?;
        self.outcomes
            .lifecycle_clean_checked(c, &**gate)
            .map_err(|_| error(c))?;
        self.clean_portable(c)?;
        let finish = CommandSpec {
            idempotency_key: format!("und:lifecycle:finish:{}", c.operation_id),
            input_hash: hash,
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.episodes
            .writer
            .command(
                &finish,
                || {
                    if gate(c) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected(
                            "understanding_lifecycle_revoked".into(),
                        ))
                    }
                },
                |tx| {
                    tx.execute(
                        "UPDATE und_lifecycle_operations SET complete=1 WHERE operation_id=?1",
                        [c.operation_id.to_string()],
                    )?;
                    tx.emit(
                        "work.lifecycle.complete",
                        serde_json::json!({"operation_id":c.operation_id,"reexecute_model":false}),
                    )?;
                    Ok(serde_json::json!(true))
                },
            )
            .map_err(|_| error(c))?;
        self.check(c)?;
        Ok(receipt(c))
    }
}
fn receipt(c: &LifecycleCommand) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "UND".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining: 0,
        complete: true,
    }
}
