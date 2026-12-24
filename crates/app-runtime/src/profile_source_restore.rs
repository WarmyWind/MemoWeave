//! Rebuild permitted library data in the receiver's private candidate after retirement.
use super::{
    MigrationReplayError, MigrationSourceError, migration_archive, recover_retirement_request,
    retrieval_restore::rebuild_fulltext,
    semantic_restore::{RebuiltSemantic, RecoveryQuestions, SemanticRecoveryIndex},
};
use crate::{
    profile::{LocalProfile, ProfileError, memory_resource},
    work_registry::WorkGate,
};
use memoweave_domain::{
    EntityId, RevisionRef, RunId, SourceRef, TimeMark, TimeRange,
    ports::{AccessScope, LifecycleAction, LifecycleCommand, PortableKind, PortableObject},
};
use memoweave_ingestion::{
    ArchivedSourceRevision, Availability, DocumentUnit, EvidenceLocator, EvidenceRef,
    EvidenceResolver, IngestionError, ProcessingState, RepresentationView, ResolvedEvidence,
    SourceLifecycle, SourceRecord, SourceRestoreBatch, SourceStore, TextArtifact,
    UnavailableReason,
};
use memoweave_lifecycle::{
    DeletionCoordinator, DurableDeletionCheckpoint, RecoveredBackup,
    restore::{ReplayedArchive, replay_archive},
    retention::{RetentionEntry, source_binary_key, source_text_key},
    sha256,
};
use memoweave_memory::{
    EntityRevision, FactView, MemoryError, MemoryQuery, MemoryRepository,
    recovery::{MemoryRecoveryControl, MemoryRecoveryReceipt, PreparedMemory},
};
use memoweave_model_gateway::LocalProvider;
use memoweave_policy::{
    DataRoute, PolicyCacheStamp, PolicySnapshot, Resource, ScopeQuery, Stage, UseScope,
};
use memoweave_procedures::{
    ExampleRecord, ExampleRepository, MethodRecord, MethodRepository, MethodSearch, ProcedureError,
    StoredCandidate,
    lifecycle::ProcedureLifecycle,
    recovery::{ProcedureRecoveryControl, ProcedureRecoveryReceipt},
};
use memoweave_reporting::{
    ReportBasisVersion, ReportListPage, ReportRepository, ReportingError,
    recovery::{
        RecoveredReport, RecoveredReportRevision, ReportRecoveryControl, ReportRecoveryReceipt,
    },
};
use memoweave_retrieval::{FulltextIndex, FulltextQuery, FulltextResult, RetrievalError};
use memoweave_storage::{BlobStore, DatabaseKey, MigrationRegistry, ProtectedDocument, Storage};
use memoweave_sync::primary_migration::{
    ControlCheckPurpose, ControlCheckpoint, MigrationCheckError,
};
use memoweave_tasks::{
    TaskError, TaskRecord, TaskRepository, TaskRevisionSnapshot,
    recovery::{TaskRecoveryControl, TaskRecoveryReceipt},
};
use memoweave_understanding::{
    UnderstandingError,
    episodes::EpisodeView,
    outcomes::{EventIdSnapshot, OutcomeStore, WorkEventRecord},
    project_reviews::ProjectReviewStore,
    recovery::{PreparedUnderstanding, UnderstandingRecoveryControl, UnderstandingRecoveryReceipt},
    work_threads::{EpisodeStore, ThreadRecord},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

const MAX_RULES_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceRules {
    backup: RunId,
    sources: BTreeMap<String, SourceRule>,
    #[serde(default, skip_serializing_if = "MemoryRecoveryControl::is_empty")]
    memory: MemoryRecoveryControl,
    #[serde(
        default,
        skip_serializing_if = "UnderstandingRecoveryControl::is_empty"
    )]
    understanding: UnderstandingRecoveryControl,
    #[serde(default, skip_serializing_if = "TaskRecoveryControl::is_empty")]
    tasks: TaskRecoveryControl,
    #[serde(default, skip_serializing_if = "ReportRecoveryControl::is_empty")]
    reports: ReportRecoveryControl,
    #[serde(default, skip_serializing_if = "ProcedureRecoveryControl::is_empty")]
    procedures: ProcedureRecoveryControl,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRule {
    entity: EntityId,
    resource: Resource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current_revision: Option<RevisionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    canonical_group: Option<String>,
    permission_until: Option<i64>,
    excerpt: bool,
    transcript: bool,
    text: Option<RetentionEntry>,
    original: Option<RetentionEntry>,
}

fn scope_query(resource: Resource, snapshot: &PolicySnapshot, stage: Stage) -> ScopeQuery {
    ScopeQuery {
        stage,
        resource,
        purpose: "work_memory".into(),
        use_scope: UseScope::LongTerm,
        route: DataRoute::LocalProcess,
        epochs: snapshot.epochs.clone(),
    }
}

fn approved_until(
    policy: &PolicySnapshot,
    resource: &Resource,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Option<i64>> {
    let decision = policy.decide(
        &scope_query(resource.clone(), policy, Stage::QueryDisplay),
        now,
    );
    if !decision.allowed {
        return None;
    }
    let grant = policy
        .grants
        .iter()
        .find(|grant| decision.grants.contains(&grant.id))?;
    Some(grant.expires_at.map(|at| at.timestamp_millis()))
}

pub(super) fn source_rules(
    profile: &Arc<LocalProfile>,
    backup: RunId,
    targets: &[SourceRef],
) -> Result<Vec<u8>, MigrationSourceError> {
    let unavailable = |_| MigrationSourceError::ControlUnavailable;
    let policy = profile.policy().snapshot().map_err(unavailable)?;
    let now = chrono::Utc::now();
    let whole_profile_until = approved_until(&policy, &memory_resource(), now)
        .ok_or(MigrationSourceError::ControlUnavailable)?;
    let restrictions = DeletionCoordinator::durable_checkpoint(&profile.storage().read_view())
        .map_err(|_| MigrationSourceError::ControlUnavailable)?;
    let mut sources = BTreeMap::new();
    let records = SourceStore::recovery_records(&profile.storage().read_view(), targets)
        .map_err(|_| MigrationSourceError::ControlUnavailable)?;
    for (record, group) in records {
        if record.use_scope != UseScope::LongTerm
            || record.lifecycle != SourceLifecycle::Active
            || !profile.source_custody_allows(&record)
            || !restrictions.allows_source(&record.source)
            || !restrictions.allows_canonical_group(&group)
        {
            continue;
        }
        let Some(source_until) = approved_until(&policy, &record.resource, now) else {
            continue;
        };
        let retention = profile.retention();
        let text = retention
            .recovery_entry(&source_text_key(&record.source))
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        let original = if record.availability.raw == Availability::Available
            && restrictions.allows_original(&record.source)
        {
            retention
                .recovery_entry(&source_binary_key(&record.source))
                .map_err(|_| MigrationSourceError::ControlUnavailable)?
        } else {
            None
        };
        let inherited_deadline = profile.source_custody_deadline(&record);
        sources.insert(
            record.source.idempotency_key(),
            SourceRule {
                entity: record.revision.entity_id,
                resource: record.resource,
                current_revision: Some(record.revision),
                canonical_group: (group != format!("source:{}", record.source.idempotency_key()))
                    .then_some(group),
                permission_until: source_until
                    .into_iter()
                    .chain(whole_profile_until)
                    .chain(inherited_deadline)
                    .min(),
                excerpt: !matches!(
                    record.availability.excerpt,
                    Availability::Unavailable { .. }
                ),
                transcript: !matches!(
                    record.availability.transcript,
                    Availability::Unavailable { .. }
                ),
                text,
                original,
            },
        );
    }
    let memory =
        MemoryRecoveryControl::collect(&profile.storage().read_view(), targets, |reference| {
            let rule = sources.get(&reference.source.idempotency_key())?;
            let allowed = match &reference.locator {
                EvidenceLocator::Audio { .. } | EvidenceLocator::Screen { .. } => {
                    rule.allows_original(profile)
                }
                EvidenceLocator::Text { unit, .. } => {
                    rule.allows_text(profile)
                        && match unit {
                            DocumentUnit::TranscriptSegment { .. } => rule.transcript,
                            _ => rule.excerpt,
                        }
                }
            };
            (allowed && profile.retention().before_deadline(rule.permission_until))
                .then_some(rule.current_revision.as_ref() == Some(&reference.source_revision))
        })
        .map_err(|_| MigrationSourceError::ControlUnavailable)?;
    let access = Arc::new(RecipientScope {
        profile: profile.clone(),
        restrictions,
    });
    let (understanding, tasks, reports, procedures) =
        working_rules(access, backup, &policy, targets, &sources)
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
    let bytes = serde_json::to_vec(&SourceRules {
        backup,
        sources,
        memory,
        understanding,
        tasks,
        reports,
        procedures,
    })
    .map_err(|_| MigrationSourceError::ControlUnavailable)?;
    if bytes.len() > MAX_RULES_BYTES {
        return Err(MigrationSourceError::ControlUnavailable);
    }
    Ok(bytes)
}

fn working_rules(
    access: Arc<RecipientScope>,
    backup: RunId,
    snapshot: &PolicySnapshot,
    targets: &[SourceRef],
    rules: &BTreeMap<String, SourceRule>,
) -> Result<
    (
        UnderstandingRecoveryControl,
        TaskRecoveryControl,
        ReportRecoveryControl,
        ProcedureRecoveryControl,
    ),
    MigrationReplayError,
> {
    if rules.is_empty() {
        return Ok(Default::default());
    }
    let storage = access.profile.storage();
    let sources = recovery_source_store(
        storage,
        access.profile.blobs()?,
        access.clone(),
        Arc::new(rules.clone()),
        None,
    )?;
    let query = access.clone();
    let memory = Arc::new(MemoryRepository::new(
        storage
            .module_writer("MEM")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        sources.clone(),
        Arc::new(move |_| query.current(Stage::QueryDisplay).is_some()),
    )?);
    let (episodes, outcomes) = understanding_stores(
        storage,
        sources.clone(),
        memory.clone(),
        access.profile.identity().owner,
        true,
    )?;
    let grant = snapshot
        .grants
        .iter()
        .find(|grant| {
            snapshot
                .decide(
                    &scope_query(memory_resource(), snapshot, Stage::QueryDisplay),
                    chrono::Utc::now(),
                )
                .grants
                .contains(&grant.id)
        })
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    let command = LifecycleCommand {
        operation_id: backup,
        action: LifecycleAction::Export,
        scope: AccessScope {
            grant_id: grant.id,
            epochs: snapshot.epochs.clone(),
            allowed_sources: targets.to_vec(),
            purpose: "work_memory".into(),
        },
        targets: targets.to_vec(),
        artifacts: Default::default(),
    };
    let understanding =
        UnderstandingRecoveryControl::collect(&episodes, &outcomes, &command, |id| {
            access.restrictions.allows_event(id)
        })?;
    let tasks = TaskRecoveryControl::collect(
        &recovery_task_store(storage, sources.clone(), memory)?,
        targets,
        |id| access.restrictions.allows_event(id),
        |id| understanding.attests_event(id),
    )?;
    let reports = ReportRecoveryControl::collect(
        &recovery_report_store(storage, sources.clone(), access.clone())?,
        &command,
        |id| access.restrictions.allows_event(id),
    )?;
    let (examples, methods) = recovery_procedure_stores(storage, sources, access.clone(), None)?;
    let procedures = ProcedureRecoveryControl::collect(
        &ProcedureLifecycle::new(examples, methods, Arc::new(|_| false)),
        &command,
        |id| access.restrictions.allows_event(id),
        |id| understanding.attests_event(id),
    )?;
    Ok((understanding, tasks, reports, procedures))
}

pub(super) fn verify_source_rules(
    backup: RunId,
    checkpoint: &ControlCheckpoint,
    bytes: &[u8],
) -> Result<SourceRules, MigrationReplayError> {
    if bytes.len() > MAX_RULES_BYTES
        || checkpoint.source_rules_sha256.as_deref() != Some(sha256(bytes).as_str())
    {
        return Err(MigrationCheckError::NotTrusted.into());
    }
    let rules: SourceRules =
        serde_json::from_slice(bytes).map_err(|_| MigrationCheckError::Invalid)?;
    if rules.backup != backup {
        return Err(MigrationCheckError::NotTrusted.into());
    }
    Ok(rules)
}

pub(super) fn restore_resources(
    destination: &LocalProfile,
    operation: RunId,
    archive: &RecoveredBackup,
    checkpoint: &ControlCheckpoint,
) -> Result<BTreeMap<Resource, Option<i64>>, MigrationReplayError> {
    let bytes = zeroize::Zeroizing::new(restore_input(destination, operation, "sources")?);
    let rules = verify_source_rules(archive.identity()?.backup_id, checkpoint, &bytes)?;
    let mut resources = BTreeMap::<Resource, Option<i64>>::new();
    for rule in rules.sources.into_values() {
        resources
            .entry(rule.resource)
            .and_modify(|deadline| {
                *deadline = deadline.iter().copied().chain(rule.permission_until).min();
            })
            .or_insert(rule.permission_until);
    }
    Ok(resources)
}

fn restore_document(
    destination: &LocalProfile,
    operation: RunId,
    kind: &str,
) -> Result<ProtectedDocument, ProfileError> {
    restore_document_at(&destination.key, destination.directory(), operation, kind)
}

fn restore_input(
    destination: &LocalProfile,
    operation: RunId,
    kind: &str,
) -> Result<Vec<u8>, ProfileError> {
    restore_document(destination, operation, kind)?
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
        .ok_or(ProfileError::ControlRecoveryRequired)
}

fn restore_document_at(
    key: &memoweave_storage::ProfileKey,
    directory: &std::path::Path,
    operation: RunId,
    kind: &str,
) -> Result<ProtectedDocument, ProfileError> {
    key.protected_document(
        directory.join(format!("restore-{kind}-{operation}.aead")),
        &format!("OPS-source-restore-{kind}-v1"),
    )
    .map_err(|_| ProfileError::Authentication)
}

pub(in crate::profile) fn load_published_work(
    key: &memoweave_storage::ProfileKey,
    directory: &std::path::Path,
    operation: RunId,
    custody: crate::profile::publication::WorkCustody,
) -> Result<crate::profile::publication::PublishedWorkAccess, ProfileError> {
    let bytes = restore_document_at(key, directory, operation, "sources")?
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    if bytes.len() > MAX_RULES_BYTES || sha256(&bytes) != custody.source_rules_sha256 {
        return Err(ProfileError::ControlRecoveryRequired);
    }
    let rules: SourceRules = serde_json::from_slice(&bytes)
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok(crate::profile::publication::PublishedWorkAccess {
        previous_owner: custody.previous_owner,
        events: Arc::new(custody.events),
        entities: Arc::new(custody.entities),
        memory: Arc::new(rules.memory),
        tasks: Arc::new(rules.tasks),
        reports: Arc::new(rules.reports),
    })
}

pub(super) fn seal_restore_inputs(
    destination: &LocalProfile,
    operation: RunId,
    ledger: &[u8],
    rules: &[u8],
) -> Result<(), ProfileError> {
    for (kind, bytes) in [("denials", ledger), ("sources", rules)] {
        restore_document(destination, operation, kind)?
            .write(bytes)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    }
    Ok(())
}

pub(super) struct RecipientScope {
    pub(super) profile: Arc<LocalProfile>,
    restrictions: DurableDeletionCheckpoint,
}

impl RecipientScope {
    pub(super) fn current(&self, stage: Stage) -> Option<PolicyCacheStamp> {
        let policy = self.profile.policy();
        let stamp = policy.cache_stamp().ok()?;
        (stamp.epochs.deletion == self.restrictions.deletion_epoch
            && self.profile.memory_allowed(stage)
            && policy
                .global_stop()
                .is_ok_and(|control| control.is_none_or(|value| !value.blocked))
            && policy.cache_is_current(&stamp))
        .then_some(stamp)
    }

    fn read_current<T, E>(
        &self,
        unavailable: impl Fn() -> E,
        read: impl FnOnce(&memoweave_domain::Epochs) -> Result<T, E>,
    ) -> Result<T, E> {
        let stamp = self.current(Stage::QueryDisplay).ok_or_else(&unavailable)?;
        let result = read(&stamp.epochs)?;
        if self.profile.policy().cache_is_current(&stamp)
            && self.current(Stage::QueryDisplay).is_some()
        {
            Ok(result)
        } else {
            Err(unavailable())
        }
    }
}

impl SourceRule {
    fn authorized(&self, receiver: &RecipientScope, record: &SourceRecord, stage: Stage) -> bool {
        let profile = &receiver.profile;
        if self.entity != record.revision.entity_id
            || self.resource != record.resource
            || !profile.retention().before_deadline(self.permission_until)
            || !receiver.restrictions.allows_source(&record.source)
            || !receiver.restrictions.allows_canonical_group(
                self.canonical_group
                    .as_deref()
                    .unwrap_or(&format!("source:{}", record.source.idempotency_key())),
            )
        {
            return false;
        }
        receiver.current(stage).is_some_and(|stamp| {
            let query = ScopeQuery {
                stage,
                resource: record.resource.clone(),
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::LocalProcess,
                epochs: stamp.epochs.clone(),
            };
            profile
                .policy()
                .decide(&query, chrono::Utc::now())
                .is_ok_and(|result| result.allowed)
                && profile.policy().cache_is_current(&stamp)
        })
    }

    fn allows_text(&self, profile: &LocalProfile) -> bool {
        (self.excerpt || self.transcript)
            && self
                .text
                .as_ref()
                .is_some_and(|entry| profile.retention().allows_recovery(entry))
    }

    fn allows_original(&self, profile: &LocalProfile) -> bool {
        self.original
            .as_ref()
            .is_some_and(|entry| profile.retention().allows_recovery(entry))
    }
}

fn recovery_source_store(
    storage: &Storage,
    blobs: BlobStore,
    receiver: Arc<RecipientScope>,
    rules: Arc<BTreeMap<String, SourceRule>>,
    questions: Option<Arc<RecoveryQuestions>>,
) -> Result<Arc<SourceStore>, ProfileError> {
    let active = receiver.clone();
    let access_rules = rules.clone();
    let binary = receiver.clone();
    let binary_rules = rules.clone();
    let questions_access = questions.clone();
    Ok(Arc::new(
        SourceStore::new(
            storage
                .module_writer("ING")
                .map_err(|_| ProfileError::Storage)?,
            storage.read_view(),
            Arc::new(blobs),
            Arc::new(move |record, stage| {
                if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                    return matches!(stage, Stage::Persist | Stage::Parse | Stage::QueryDisplay)
                        && questions_access
                            .as_ref()
                            .is_some_and(|scope| scope.permits(record));
                }
                access_rules
                    .get(&record.source.idempotency_key())
                    .is_some_and(|rule| rule.authorized(&active, record, stage))
            }),
        )
        .with_binary_access_gate(Arc::new(move |record| {
            binary_rules
                .get(&record.source.idempotency_key())
                .is_some_and(|rule| {
                    binary.restrictions.allows_original(&record.source)
                        && rule.allows_original(&binary.profile)
                })
        }))
        .with_text_retention_gate(Arc::new(move |record| {
            if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                return questions
                    .as_ref()
                    .is_some_and(|scope| scope.permits(record));
            }
            rules
                .get(&record.source.idempotency_key())
                .is_some_and(|rule| rule.allows_text(&receiver.profile))
        })),
    ))
}

fn understanding_stores(
    storage: &Storage,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    owner: EntityId,
    archive_read: bool,
) -> Result<(Arc<EpisodeStore>, OutcomeStore), MigrationReplayError> {
    let writer = storage
        .module_writer("UND")
        .map_err(|_| ProfileError::Storage)?;
    let episodes = Arc::new(EpisodeStore::new(
        writer.clone(),
        storage.read_view(),
        sources.clone(),
        Arc::new(move |input| archive_read && input.use_scope == UseScope::LongTerm),
    ));
    let reviews = Arc::new(ProjectReviewStore::new(
        writer.clone(),
        storage.read_view(),
        sources.clone(),
        memory.clone(),
        Arc::new(|_| false),
    )?);
    let outcomes = OutcomeStore::new(
        writer,
        storage.read_view(),
        sources,
        episodes.clone(),
        memory,
        owner,
        Arc::new(|_| false),
        Arc::new(|_| Err(UnderstandingError::Unavailable)),
        Arc::new(|| TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        }),
    )
    .with_project_reviews(reviews);
    Ok((episodes, outcomes))
}

fn recovery_task_store(
    storage: &Storage,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
) -> Result<TaskRepository, ProfileError> {
    let canonical = memoweave_ingestion::canonical_links::CanonicalLinks::new(
        storage
            .module_writer("ING")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        sources.clone(),
        memoweave_ingestion::duplicates::DuplicateDetector::new(
            sources.clone(),
            Arc::new(|_| false),
        ),
        Arc::new(|_| false),
    );
    Ok(TaskRepository::new(
        storage
            .module_writer("TSK")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        sources,
        memory,
        Arc::new(canonical),
        Arc::new(|_| false),
    ))
}

fn recovery_report_store(
    storage: &Storage,
    sources: Arc<SourceStore>,
    access: Arc<RecipientScope>,
) -> Result<ReportRepository, MigrationReplayError> {
    Ok(ReportRepository::new(
        storage
            .module_writer("RPT")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        sources,
        Arc::new(move |id, scope, epochs| {
            *scope == UseScope::LongTerm
                && access.restrictions.allows_event(id)
                && access
                    .current(Stage::QueryDisplay)
                    .is_some_and(|stamp| &stamp.epochs == epochs)
        }),
    )?
    .with_write_authority(Arc::new(|_, _, _| false)))
}

fn recovery_procedure_stores(
    storage: &Storage,
    sources: Arc<SourceStore>,
    access: Arc<RecipientScope>,
    outcomes: Option<Arc<OutcomeStore>>,
) -> Result<(Arc<ExampleRepository>, Arc<MethodRepository>), ProfileError> {
    let writer = storage
        .module_writer("PRC")
        .map_err(|_| ProfileError::Storage)?;
    let clock = Arc::new(|| TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 0,
    });
    let example_access = access.clone();
    let examples = Arc::new(
        ExampleRepository::new(
            writer.clone(),
            storage.read_view(),
            sources.clone(),
            Arc::new(|_| Err(ProcedureError::Unavailable)),
            Arc::new(move |input| {
                input.use_scope == UseScope::LongTerm
                    && example_access
                        .current(Stage::QueryDisplay)
                        .is_some_and(|stamp| stamp.epochs == input.epochs)
            }),
            clock.clone(),
        )
        .with_restored_event_gate(Arc::new(move |id, epochs| {
            outcomes
                .as_ref()
                .is_some_and(|store| store.event(id, &UseScope::LongTerm, epochs).is_ok())
        }))
        .read_only(),
    );
    let methods = Arc::new(
        MethodRepository::new(
            writer,
            storage.read_view(),
            examples.clone(),
            sources,
            Arc::new(move |id, scope, epochs| {
                *scope == UseScope::LongTerm
                    && access.restrictions.allows_event(id)
                    && access
                        .current(Stage::QueryDisplay)
                        .is_some_and(|stamp| &stamp.epochs == epochs)
            }),
            clock,
        )
        .read_only(),
    );
    Ok((examples, methods))
}

/// Candidate contents keep ING's normal read gates and stay outside main.db.
pub struct RebuiltSources {
    store: Arc<SourceStore>,
    lexical: FulltextIndex,
    semantic: Arc<SemanticRecoveryIndex>,
    memory: Arc<MemoryRepository>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    tasks: TaskRepository,
    reports: ReportRepository,
    examples: Arc<ExampleRepository>,
    methods: Arc<MethodRepository>,
    procedure_control: ProcedureRecoveryControl,
    receiver: Arc<RecipientScope>,
    pub sources: Vec<SourceRef>,
    pub commit_sequence: u64,
    pub lexical_documents: usize,
    pub memory_recovery: MemoryRecoveryReceipt,
    pub understanding_recovery: UnderstandingRecoveryReceipt,
    pub task_recovery: TaskRecoveryReceipt,
    pub report_recovery: ReportRecoveryReceipt,
    pub procedure_recovery: ProcedureRecoveryReceipt,
    pub candidate_commit_sequence: u64,
}

impl RebuiltSources {
    pub fn current(&self, source: &SourceRef) -> Result<SourceRecord, IngestionError> {
        self.store.current(source, &UseScope::LongTerm)
    }

    pub fn view(&self, source: &SourceRef) -> Result<RepresentationView, IngestionError> {
        self.store.view(source, &UseScope::LongTerm)
    }

    pub fn original(&self, source: &SourceRef) -> Result<Vec<u8>, IngestionError> {
        self.store.display_raw_bytes(source, &UseScope::LongTerm)
    }

    pub fn resolve(&self, evidence: &EvidenceRef) -> Result<ResolvedEvidence, IngestionError> {
        self.store.resolve(evidence, &UseScope::LongTerm)
    }

    pub fn search_fulltext(
        &self,
        request: &FulltextQuery,
    ) -> Result<FulltextResult, RetrievalError> {
        self.lexical.search(request)
    }

    /// Embeds only the candidate's currently permitted text with the local model.
    pub fn rebuild_semantic(
        &self,
        local: Arc<LocalProvider>,
        live: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<RebuiltSemantic, MigrationReplayError> {
        self.semantic.rebuild(local, Arc::new(live))
    }

    fn read_memory<T>(
        &self,
        read: impl FnOnce() -> Result<T, MemoryError>,
    ) -> Result<T, MemoryError> {
        self.receiver
            .read_current(|| MemoryError::Unavailable, |_| read())
    }

    pub fn query_memory(&self, query: &MemoryQuery) -> Result<Vec<FactView>, MemoryError> {
        if query.use_scope != UseScope::LongTerm {
            return Err(MemoryError::Unavailable);
        }
        self.read_memory(|| self.memory.query(query))
    }

    pub fn memory_revision(
        &self,
        revision: &RevisionRef,
        historical: bool,
    ) -> Result<FactView, MemoryError> {
        self.read_memory(|| {
            self.memory
                .read_fact(revision, &UseScope::LongTerm, historical)
        })
    }

    pub fn memory_entity(&self, id: EntityId) -> Result<EntityRevision, MemoryError> {
        self.read_memory(|| self.memory.resolve_entity(id))
    }

    fn read_understanding<T>(
        &self,
        read: impl FnOnce(&memoweave_domain::Epochs) -> Result<T, UnderstandingError>,
    ) -> Result<T, UnderstandingError> {
        self.receiver
            .read_current(|| UnderstandingError::Unavailable, read)
    }

    pub fn work_episode(&self, id: EntityId) -> Result<EpisodeView, UnderstandingError> {
        self.read_understanding(|_| self.episodes.episode(id, &UseScope::LongTerm))
    }

    pub fn work_thread(&self, id: EntityId) -> Result<ThreadRecord, UnderstandingError> {
        self.read_understanding(|_| self.episodes.thread(id, &UseScope::LongTerm))
    }

    pub fn work_event(
        &self,
        id: EntityId,
        known_at: Option<&TimeMark>,
    ) -> Result<WorkEventRecord, UnderstandingError> {
        self.read_understanding(|epochs| match known_at {
            Some(at) => self
                .outcomes
                .event_as_known(id, &UseScope::LongTerm, epochs, at),
            None => self.outcomes.event(id, &UseScope::LongTerm, epochs),
        })
    }

    pub fn work_events(
        &self,
        period: Option<&TimeRange>,
        known_at: &TimeMark,
    ) -> Result<EventIdSnapshot, UnderstandingError> {
        self.read_understanding(|epochs| {
            let mut snapshot =
                self.outcomes
                    .snapshot_event_ids(&UseScope::LongTerm, period, known_at)?;
            for pointers in [&mut snapshot.matched, &mut snapshot.unknown_occurrence] {
                let mut visible = Vec::new();
                for pointer in std::mem::take(pointers) {
                    match self.outcomes.event_as_known(
                        pointer.id,
                        &UseScope::LongTerm,
                        epochs,
                        known_at,
                    ) {
                        Ok(_) => visible.push(pointer),
                        Err(UnderstandingError::Unavailable) => (),
                        Err(error) => return Err(error),
                    }
                }
                *pointers = visible;
            }
            Ok(snapshot)
        })
    }

    pub fn task(&self, id: EntityId) -> Result<TaskRecord, TaskError> {
        self.receiver.read_current(
            || TaskError::Unavailable,
            |_| self.tasks.task(id, &UseScope::LongTerm),
        )
    }

    pub fn task_revision(
        &self,
        revision: &RevisionRef,
        historical: bool,
    ) -> Result<TaskRecord, TaskError> {
        self.receiver.read_current(
            || TaskError::Unavailable,
            |_| {
                self.tasks
                    .read_snapshot_revision(revision, &UseScope::LongTerm, historical)
            },
        )
    }

    pub fn task_snapshot(
        &self,
        known_at: Option<&TimeMark>,
    ) -> Result<TaskRevisionSnapshot, TaskError> {
        self.receiver.read_current(
            || TaskError::Unavailable,
            |_| self.tasks.snapshot_revisions(&UseScope::LongTerm, known_at),
        )
    }

    pub fn tasks_for_evidence(
        &self,
        evidence: &[EvidenceRef],
    ) -> Result<Vec<TaskRecord>, TaskError> {
        self.receiver.read_current(
            || TaskError::Unavailable,
            |_| self.tasks.for_evidence(evidence, &UseScope::LongTerm),
        )
    }

    pub fn report(&self, id: EntityId) -> Result<RecoveredReport, ReportingError> {
        self.receiver.read_current(
            || ReportingError::Incomplete,
            |epochs| self.reports.recovered_report(id, epochs),
        )
    }

    pub fn report_revision(
        &self,
        revision: &RevisionRef,
    ) -> Result<RecoveredReportRevision, ReportingError> {
        self.receiver.read_current(
            || ReportingError::Incomplete,
            |epochs| self.reports.recovered_revision(revision, epochs),
        )
    }

    pub fn report_available_basis(
        &self,
        id: EntityId,
    ) -> Result<Option<ReportBasisVersion>, ReportingError> {
        self.receiver.read_current(
            || ReportingError::Incomplete,
            |epochs| self.reports.recovered_available_basis(id, epochs),
        )
    }

    pub fn report_page(
        &self,
        after: Option<EntityId>,
        size: u32,
    ) -> Result<ReportListPage, ReportingError> {
        self.receiver.read_current(
            || ReportingError::Incomplete,
            |epochs| self.reports.long_term_page(epochs, after, size),
        )
    }

    pub fn procedure_example(&self, id: EntityId) -> Result<ExampleRecord, ProcedureError> {
        self.receiver.read_current(
            || ProcedureError::Unavailable,
            |epochs| {
                if !self.receiver.restrictions.allows_event(id) {
                    return Err(ProcedureError::Unavailable);
                }
                self.examples.get(id, &UseScope::LongTerm, epochs)
            },
        )
    }

    pub fn procedure_candidate(&self, id: EntityId) -> Result<StoredCandidate, ProcedureError> {
        self.receiver.read_current(
            || ProcedureError::Unavailable,
            |epochs| {
                if !self.procedure_control.is_unadopted(id)
                    || !self.receiver.restrictions.allows_event(id)
                {
                    return Err(ProcedureError::Unavailable);
                }
                self.examples.candidate(id, &UseScope::LongTerm, epochs)
            },
        )
    }

    pub fn procedure_method(&self, id: EntityId) -> Result<MethodRecord, ProcedureError> {
        self.receiver.read_current(
            || ProcedureError::Unavailable,
            |epochs| self.methods.get(id, &UseScope::LongTerm, epochs),
        )
    }

    pub fn procedure_revision(
        &self,
        revision: &RevisionRef,
    ) -> Result<MethodRecord, ProcedureError> {
        self.receiver.read_current(
            || ProcedureError::Unavailable,
            |epochs| self.methods.archived_method_revision(revision, epochs),
        )
    }

    pub fn confirmed_procedures(
        &self,
        project: Option<EntityId>,
    ) -> Result<MethodSearch, ProcedureError> {
        self.receiver.read_current(
            || ProcedureError::Unavailable,
            |epochs| self.methods.confirmed_in_project(project, epochs),
        )
    }
}

pub fn rebuild_migration_sources(
    destination: Arc<LocalProfile>,
    operation: RunId,
    retirement_receipt: &[u8],
    archive: &RecoveredBackup,
    live: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<RebuiltSources, MigrationReplayError> {
    if destination.publication().is_some_and(|selected| selected.receipt.operation == operation) {
        return Err(ProfileError::ControlRecoveryRequired.into());
    }
    Ok(materialize_migration(
        destination,
        operation,
        retirement_receipt,
        archive,
        Arc::new(live),
        open_preview_store,
    )?
    .rebuilt)
}

pub(super) struct MaterializedMigration {
    pub rebuilt: RebuiltSources,
    pub storage: Storage,
    pub old_deletion_epoch: u64,
    pub old_deletion_sha256: String,
    pub old_deletions: Vec<u8>,
    pub retention: Vec<RetentionEntry>,
    pub custody: crate::profile::publication::PublishedSourceRules,
    pub work: crate::profile::publication::WorkCustody,
}

pub(super) fn materialize_migration(
    destination: Arc<LocalProfile>,
    operation: RunId,
    retirement_receipt: &[u8],
    archive: &RecoveredBackup,
    live: WorkGate,
    open: impl FnOnce(
        &LocalProfile,
        RunId,
        &str,
        &WorkGate,
    ) -> Result<(Storage, BlobStore), MigrationReplayError>,
) -> Result<MaterializedMigration, MigrationReplayError> {
    let pending = recover_retirement_request(&destination, operation)?;
    let identity = archive.identity()?;
    if *pending.request().archive() != migration_archive(identity.clone()) {
        return Err(MigrationCheckError::NotTrusted.into());
    }
    let previous_owner = pending.request().primary().owner;
    let checked = pending.verify(retirement_receipt)?;
    if checked.purpose() != ControlCheckPurpose::PrimaryRetirement {
        return Err(MigrationCheckError::NotTrusted.into());
    }
    let load = |kind| restore_input(&destination, operation, kind);
    let ledger = load("denials")?;
    let checkpoint = checked.checkpoint();
    let mut rules = verify_source_rules(identity.backup_id, checkpoint, &load("sources")?)?;
    let memory_control = Arc::new(std::mem::take(&mut rules.memory));
    let understanding_control = std::mem::take(&mut rules.understanding);
    let task_control = Arc::new(std::mem::take(&mut rules.tasks));
    let report_control = Arc::new(std::mem::take(&mut rules.reports));
    let procedure_control = std::mem::take(&mut rules.procedures);
    let replayed = replay_archive(
        archive,
        &checkpoint.watermark.epochs,
        &checkpoint.deletion_sha256,
        &ledger,
        &|| live(),
    )?;
    let restrictions = DeletionCoordinator::durable_checkpoint(&destination.storage().read_view())?;
    let receiver = Arc::new(RecipientScope {
        profile: destination.clone(),
        restrictions,
    });
    let stamp = receiver
        .current(Stage::Persist)
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    let active = receiver.clone();
    let bound = stamp.clone();
    let live: WorkGate = Arc::new(move || {
        live()
            && active.profile.policy().cache_is_current(&bound)
            && active.current(Stage::Persist).is_some()
            && active.current(Stage::QueryDisplay).is_some()
    });
    if !live() {
        return Err(RetrievalError::Unavailable.into());
    }
    let batches = source_batches(&receiver, &rules, &replayed)?;
    let source_commitment = SourceRestoreBatch::commitment(&batches)?;
    let commitment =
        sha256(format!("{source_commitment}:{}", receiver.restrictions.sha256).as_bytes());
    let keys = batches
        .iter()
        .map(|batch| batch.revisions.last().unwrap().record.source.clone())
        .collect::<Vec<_>>();
    let retention = selected_retention(&batches, &rules.sources)?;
    let custody = keys
        .iter()
        .zip(&batches)
        .map(|(source, batch)| {
            let key = source.idempotency_key();
            let rule = rules.sources.get(&key).ok_or(ProfileError::ControlRecoveryRequired)?;
            Ok((key, crate::profile::publication::SourceCustody {
                source: source.clone(),
                entity: rule.entity,
                resource: rule.resource.clone(),
                permission_until: rule.permission_until,
                original: batch.original.is_some(),
            }))
        })
        .collect::<Result<_, ProfileError>>()?;
    let (storage, blobs) = open(&destination, operation, &commitment, &live)?;
    let questions = Arc::new(RecoveryQuestions::default());
    let store = recovery_source_store(
        &storage,
        blobs,
        receiver.clone(),
        Arc::new(rules.sources),
        Some(questions.clone()),
    )?;
    let commit_sequence =
        store.restore_sources(operation, &batches, stamp.epochs.clone(), || live())?;
    let objects = archived_objects(&replayed, "MEM", |_, _| true)?;
    let prepared = PreparedMemory::prepare(objects, &memory_control, store.as_ref())?;
    let entity_evidence = prepared.entity_evidence();
    let reader = receiver.clone();
    let catalog = prepared.catalog_gate(store.clone(), move || {
        reader.current(Stage::QueryDisplay).is_some()
    });
    let memory = Arc::new(
        MemoryRepository::new(
            storage
                .module_writer("MEM")
                .map_err(|_| ProfileError::Storage)?,
            storage.read_view(),
            store.clone(),
            catalog,
        )?
        .with_recovery_control(memory_control),
    );
    let memory_recovery =
        memory.restore_candidate(operation, &prepared, stamp.epochs.clone(), || live())?;
    let objects = archived_objects(&replayed, "UND", |kind, id| {
        kind != &PortableKind::Outcome || receiver.restrictions.allows_event(id)
    })?;
    let prepared =
        PreparedUnderstanding::prepare(objects, &understanding_control, &store, &memory)?;
    let (episodes, mut outcomes) = understanding_stores(
        &storage,
        store.clone(),
        memory.clone(),
        destination.identity().owner,
        false,
    )?;
    let query = receiver.clone();
    let understanding_recovery = prepared.restore(
        &episodes,
        &mut outcomes,
        operation,
        stamp.epochs.clone(),
        || live(),
        Arc::new(move |epochs| {
            query
                .current(Stage::QueryDisplay)
                .is_some_and(|stamp| &stamp.epochs == epochs)
        }),
    )?;
    let work = crate::profile::publication::WorkCustody {
        source_rules_sha256: checkpoint.source_rules_sha256.clone()
            .ok_or(ProfileError::ControlRecoveryRequired)?,
        previous_owner,
        events: outcomes.recovered_read_proofs(),
        entities: entity_evidence,
    };
    let outcomes = Arc::new(outcomes);
    let query = receiver.clone();
    let unavailable = memoweave_domain::Epochs {
        policy: 0,
        deletion: 0,
    };
    let tasks = recovery_task_store(&storage, store.clone(), memory.clone())?
        .with_outcomes(
            outcomes.clone(),
            Arc::new(move || {
                query
                    .current(Stage::QueryDisplay)
                    .map_or_else(|| unavailable.clone(), |stamp| stamp.epochs)
            }),
        )
        .with_recovery_control(task_control);
    let prepared_tasks = tasks.prepare_recovery(archived_objects(&replayed, "TSK", |_, id| {
        receiver.restrictions.allows_event(id)
    })?)?;
    let task_recovery =
        tasks.restore_candidate(operation, &prepared_tasks, stamp.epochs.clone(), || live())?;
    let reports = recovery_report_store(&storage, store.clone(), receiver.clone())?
        .with_recovery_control(report_control);
    let prepared_reports = reports.prepare_recovery(
        archived_objects(&replayed, "RPT", |_, _| true)?,
        &stamp.epochs,
    )?;
    let report_recovery =
        reports.restore_candidate(operation, &prepared_reports, &stamp.epochs, || live())?;
    let (examples, methods) = recovery_procedure_stores(
        &storage,
        store.clone(),
        receiver.clone(),
        Some(outcomes.clone()),
    )?;
    let procedures =
        ProcedureLifecycle::new(examples.clone(), methods.clone(), Arc::new(|_| false));
    let event_allowed = |id| {
        outcomes
            .event(id, &UseScope::LongTerm, &stamp.epochs)
            .is_ok()
    };
    let prepared_procedures = procedures.prepare_recovery(
        archived_objects(&replayed, "PRC", |_, id| {
            receiver.restrictions.allows_event(id)
        })?,
        &procedure_control,
        &stamp.epochs,
        |id| receiver.restrictions.allows_event(id),
        event_allowed,
    )?;
    let procedure_recovery = procedures.restore_candidate(
        operation,
        &prepared_procedures,
        &stamp.epochs,
        || live(),
        event_allowed,
    )?;
    let (lexical, lexical_documents) = rebuild_fulltext(
        &storage,
        receiver.clone(),
        store.clone(),
        memory.clone(),
        &keys,
        operation,
        live,
    )?;
    let semantic = SemanticRecoveryIndex::new(
        &storage,
        receiver.clone(),
        store.clone(),
        memory.clone(),
        questions,
        operation,
    )?;
    let candidate_commit_sequence = storage.memory_seq().map_err(|_| ProfileError::Storage)?;
    let rebuilt = RebuiltSources {
        store,
        lexical,
        semantic,
        memory,
        episodes,
        outcomes,
        tasks,
        reports,
        examples,
        methods,
        procedure_control,
        receiver,
        sources: keys,
        commit_sequence,
        lexical_documents,
        memory_recovery,
        understanding_recovery,
        task_recovery,
        report_recovery,
        procedure_recovery,
        candidate_commit_sequence,
    };
    Ok(MaterializedMigration {
        rebuilt,
        storage,
        old_deletion_epoch: checkpoint.watermark.epochs.deletion,
        old_deletion_sha256: checkpoint.deletion_sha256.clone(),
        old_deletions: ledger,
        retention,
        custody,
        work,
    })
}

fn selected_retention(
    batches: &[SourceRestoreBatch<'_>],
    rules: &BTreeMap<String, SourceRule>,
) -> Result<Vec<RetentionEntry>, MigrationReplayError> {
    let mut selected = Vec::new();
    for batch in batches {
        let source = &batch
            .revisions
            .last()
            .ok_or(IngestionError::Invalid)?
            .record
            .source;
        let rule = rules
            .get(&source.idempotency_key())
            .ok_or(ProfileError::ControlRecoveryRequired)?;
        let text = batch.revisions.iter().any(|revision| {
            !revision.representation.units.is_empty()
                || !revision.representation.extensions.is_empty()
        });
        for (entry, key) in [
            (text.then_some(&rule.text), source_text_key(source)),
            (
                batch.original.is_some().then_some(&rule.original),
                source_binary_key(source),
            ),
        ] {
            if let Some(entry) = entry {
                let entry = entry
                    .as_ref()
                    .ok_or(ProfileError::ControlRecoveryRequired)?;
                if entry.registration.key != key
                    || entry.registration.owner != "ING"
                    || entry.registration.sources.as_slice() != std::slice::from_ref(source)
                {
                    return Err(ProfileError::ControlRecoveryRequired.into());
                }
                selected.push(entry.clone());
            }
        }
    }
    Ok(selected)
}

fn open_preview_store(
    destination: &LocalProfile,
    operation: RunId,
    commitment: &str,
    _: &WorkGate,
) -> Result<(Storage, BlobStore), MigrationReplayError> {
    let candidate = destination
        .directory()
        .join("source-rebuild")
        .join(operation.to_string())
        .join(commitment);
    std::fs::create_dir_all(&candidate).map_err(|_| ProfileError::Storage)?;
    let mut registry = MigrationRegistry::default();
    for migration in [
        memoweave_ingestion::migration(),
        memoweave_ingestion::binary_retention_migration(),
        memoweave_ingestion::canonical_links::canonical_links_migration(),
        memoweave_ingestion::lifecycle_migration(),
        memoweave_memory::migration(),
        memoweave_memory::lifecycle::lifecycle_migration(),
        memoweave_memory::proposal_migration(),
        memoweave_memory::lifecycle::cleanup_migration(),
        memoweave_memory::lifecycle::reassessment_migration(),
        memoweave_understanding::work_threads::migration(),
        memoweave_understanding::outcomes::outcome_migration(),
        memoweave_understanding::project_reviews::project_review_migration(),
        memoweave_understanding::lifecycle::lifecycle_migration(),
        memoweave_tasks::migration(),
        memoweave_tasks::user_operations_migration(),
        memoweave_tasks::verification_reminder_migration(),
        memoweave_tasks::task_lifecycle_migration(),
        memoweave_reporting::report_migration(),
        memoweave_reporting::report_lifecycle_migration(),
        memoweave_reporting::report_reassessment_migration(),
        memoweave_reporting::recovery::report_recovery_migration(),
        memoweave_procedures::migration(),
        memoweave_procedures::candidate_migration(),
        memoweave_procedures::method_migration(),
        memoweave_procedures::lifecycle::lifecycle_migration(),
        memoweave_procedures::recovery::procedure_recovery_migration(),
        memoweave_retrieval::migration(),
        memoweave_retrieval::index_generation::semantic_migration(),
        memoweave_retrieval::lifecycle::lifecycle_migration(),
        memoweave_retrieval::exact_term_document_migration(),
        memoweave_retrieval::lifecycle::text_expiry_migration(),
    ] {
        registry
            .register(migration)
            .map_err(|_| ProfileError::Storage)?;
    }
    let key = destination
        .key
        .derive(&format!(
            "memoweave/source-rebuild/v1/{operation}/{commitment}"
        ))
        .map_err(|_| ProfileError::Authentication)?;
    let storage = Storage::open(
        candidate.join("rebuild.db"),
        DatabaseKey::from_bytes(*key),
        &registry,
    )
    .map_err(|_| ProfileError::Storage)?;
    let blobs = BlobStore::new(candidate.join("blobs"), &destination.key)
        .map_err(|_| ProfileError::Storage)?;
    Ok((storage, blobs))
}

fn archived_objects(
    archive: &ReplayedArchive<'_>,
    module: &str,
    allowed: impl Fn(&PortableKind, EntityId) -> bool,
) -> Result<Vec<PortableObject>, MigrationCheckError> {
    archive
        .manifest()
        .objects
        .iter()
        .filter(|item| item.module_id == module && allowed(&item.kind, item.revision.entity_id))
        .map(|item| {
            let bytes = archive
                .file(&item.relative_path)
                .ok_or(MigrationCheckError::Invalid)?;
            serde_json::from_slice(bytes).map_err(|_| MigrationCheckError::Invalid)
        })
        .collect()
}

fn source_batches<'a>(
    receiver: &RecipientScope,
    rules: &SourceRules,
    backup: &'a ReplayedArchive<'_>,
) -> Result<Vec<SourceRestoreBatch<'a>>, MigrationReplayError> {
    let originals = backup
        .manifest()
        .originals
        .iter()
        .map(|original| (original.source.idempotency_key(), original))
        .collect::<BTreeMap<_, _>>();
    let mut batches = BTreeMap::new();
    for item in backup
        .manifest()
        .objects
        .iter()
        .filter(|entry| entry.kind == PortableKind::Source)
    {
        let body = backup
            .file(&item.relative_path)
            .ok_or(MigrationCheckError::Invalid)?;
        let object = serde_json::from_slice(body).map_err(|_| MigrationCheckError::Invalid)?;
        let mut archived = ArchivedSourceRevision::decode(object)?;
        let key = archived.record.source.idempotency_key();
        let Some(rule) = rules.sources.get(&key) else {
            continue;
        };
        if !rule.authorized(receiver, &archived.record, Stage::Persist) {
            continue;
        }
        let text = rule.allows_text(&receiver.profile);
        let original = originals
            .get(&key)
            .filter(|_| {
                receiver
                    .restrictions
                    .allows_original(&archived.record.source)
                    && rule.allows_original(&receiver.profile)
            })
            .and_then(|original| backup.file(&original.relative_path));
        if !text && original.is_none() {
            continue;
        }
        let unavailable = || Availability::Unavailable {
            reason: UnavailableReason::PermissionDenied,
        };
        let mut excerpt = text && rule.excerpt;
        let mut transcript = text && rule.transcript;
        for extension in &archived.representation.extensions {
            let valid = extension.dependencies.iter().all(|witness| {
                rules
                    .sources
                    .get(&witness.source.idempotency_key())
                    .and_then(|parent| parent.current_revision.as_ref())
                    == Some(&witness.source_revision)
            });
            if !valid {
                match extension.artifact {
                    TextArtifact::Excerpt => excerpt = false,
                    TextArtifact::Transcript => transcript = false,
                }
            }
        }
        archived.restrict_text(excerpt, transcript);
        if original.is_none() {
            archived.record.availability.raw = unavailable();
            archived.record.availability.image = unavailable();
            archived.representation.image_layout = None;
        } else {
            archived.record.availability.raw = Availability::Available;
        }
        if archived.record.processing == ProcessingState::Understood {
            archived.record.processing = ProcessingState::Parsed;
        }
        batches
            .entry(key)
            .or_insert_with(|| SourceRestoreBatch {
                revisions: Vec::new(),
                original,
                canonical_group: rule.canonical_group.clone(),
            })
            .revisions
            .push(archived);
    }
    for batch in batches.values_mut() {
        batch
            .revisions
            .sort_by_key(|entry| entry.record.revision.number);
    }
    let mut selected = batches.into_values().collect::<Vec<_>>();
    SourceRestoreBatch::withdraw_unsupported_text(&mut selected);
    Ok(selected)
}
