//! Cold native owners. Production writers remain unavailable until their
//! actual producer/job adapters are configured; privacy cleanup stays usable.
use crate::{lifecycle_registry::*, profile::LocalProfile};
use memoweave_domain::*;
use memoweave_execution::{ArtifactStore, ExecutionRuntime};
use memoweave_identity::{enrollment::*, revisions::*};
use memoweave_ingestion::{
    SourceStore, canonical_links::{CanonicalGate, CanonicalLinks}, duplicates::DuplicateDetector,
};
use memoweave_memory::MemoryRepository;
use memoweave_policy::Stage;
use memoweave_procedures::{ExampleAuthority, ExampleRepository, MethodRepository};
use memoweave_reporting::ReportRepository;
use memoweave_retrieval::{FulltextIndex, semantic::SemanticIndex};
use memoweave_tasks::TaskRepository;
use memoweave_understanding::{context::*, outcomes::OutcomeStore, work_threads::EpisodeStore};
use std::{sync::{Arc, OnceLock, Weak}, time::Instant};
pub(crate) type ScopeRead = Arc<dyn Fn(&memoweave_policy::UseScope, &Epochs) -> bool + Send + Sync>;
pub(crate) struct RetrievalAccess {
    pub read: ScopeRead,
    pub index: memoweave_retrieval::access_filter::IndexGate,
}
pub(crate) struct ProducerAccess {
    pub retrieval: RetrievalAccess,
    pub tasks: memoweave_tasks::assignment::TaskCommitGate,
    pub capture_links: CanonicalGate,
    pub speaker_correction: IdentityCorrectionGate,
    pub voice_admission: Arc<crate::speaker_voice::VoiceAdmission>,
    pub semantic: SemanticAccess,
    pub procedures: ExampleAuthority,
    pub report_write: memoweave_reporting::ReportAccessGate,
}
pub(crate) struct SemanticAccess {
    pub generation: memoweave_retrieval::index_generation::GenerationGate,
    pub index: memoweave_retrieval::semantic::SemanticIndexGate,
    pub search: memoweave_retrieval::semantic::SemanticSearchGate,
}
fn now() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
pub(crate) fn cold_modules(
    profile: &Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    episodes: Arc<EpisodeStore>,
    outcomes: Arc<OutcomeStore>,
    authority: LifecycleAuthority,
    access: ProducerAccess,
) -> Result<LifecycleModules, ()> {
    let db = profile.storage();
    let reader = profile.clone();
    let current_profiles = Arc::new(OnceLock::<Weak<EnrollmentStore>>::new());
    let match_profiles = current_profiles.clone();
    let match_jobs = access.voice_admission.clone();
    let identities = Arc::new(
        IdentityStore::new(
            db.module_writer("IDN").map_err(|_| ())?,
            db.read_view(),
            IdentityServices {
                sources: sources.clone(),
                people: memory.clone(),
                read: Arc::new(move |_, _, _| {
                    crate::cleanup_scope::permits(reader.identity().profile)
                        || reader.memory_allowed(Stage::QueryDisplay)
                }),
                observations: Arc::new(move |observation| match_jobs.permits("capture-match", observation)),
                corrections: access.speaker_correction,
                lifecycle: authority.clone(),
            },
        )
        .map_err(|_| ())?
        .with_automatic_profile_gate(Arc::new(move |candidate| {
            match_profiles.get().and_then(Weak::upgrade).is_some_and(|store| {
                store.enrollment_head(candidate.profile_revision.entity_id).is_ok_and(|head| {
                    head.is_some_and(|profile| profile.enabled && profile.revision == candidate.profile_revision
                        && profile.person == candidate.person)
                })
            })
        })),
    );
    let voice_profiles = profile.clone();
    let voice_sources = sources.clone();
    let voice_identities = identities.clone();
    let voice_jobs = access.voice_admission.clone();
    let voice_control = access.voice_admission;
    let enrollment = Arc::new(
        EnrollmentStore::open_metadata(
            db.module_writer("IDN").map_err(|_| ())?,
            db.read_view(),
            EnrollmentMetadataServices {
                sources: sources.clone(),
                people: memory.clone(),
                blobs: Arc::new(profile.blobs().map_err(|_| ())?),
                access: Arc::new(move |sample, access| {
                    matches!(access, VoiceAccess::Feature)
                        && voice_profiles.memory_allowed(Stage::QueryDisplay)
                        && voice_sources.current(&sample.evidence.source, &memoweave_policy::UseScope::LongTerm)
                            .is_ok_and(|source| source.revision == sample.evidence.source_revision)
                        && voice_identities.for_source(&sample.evidence.source, &memoweave_policy::UseScope::LongTerm)
                            .is_ok_and(|records| records.iter().any(|record| {
                                record.manually_corrected && record.segment == sample.evidence
                                    && record.decision.person == Some(sample.person)
                            }))
                }),
                jobs: Arc::new(move |command| voice_jobs.permits("enroll", command)),
            },
        )
        .map_err(|_| ())?
        .with_voice_lifecycle_gate(authority.clone())
        .with_voice_control_gate(Arc::new(move |command| voice_control.permits("revoke", command))),
    );
    current_profiles.set(Arc::downgrade(&enrollment)).map_err(|_| ())?;
    let boot = BootId::new();
    let start = Instant::now();
    let context = Arc::new(ContextTracker::new(
        sources.clone(),
        memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: start.elapsed().as_millis().min(u64::MAX as u128) as u64,
            wall: now(),
        }),
        Arc::new(|_| false),
        Arc::new(|_| false),
    ));
    let procedure_read = access.retrieval.read.clone();
    let example_read = procedure_read.clone();
    let lexical = Arc::new(FulltextIndex::new(
        db.module_writer("RET").map_err(|_| ())?,
        db.read_view(),
        sources.clone(),
        memory.clone(),
        access.retrieval.index,
        Arc::new(move |q| (access.retrieval.read)(&q.query.use_scope, &q.processing_epochs)),
    ));
    let semantic = Arc::new(SemanticIndex::new(
        db.module_writer("RET").map_err(|_| ())?,
        db.read_view(),
        sources.clone(),
        memory.clone(),
        access.semantic.generation,
        access.semantic.index,
        access.semantic.search,
    ));
    let capture_sources = sources.clone();
    let canonical = Arc::new(CanonicalLinks::new(
        db.module_writer("ING").map_err(|_| ())?,
        db.read_view(),
        sources.clone(),
        DuplicateDetector::new(sources.clone(), Arc::new(move |probe| {
            crate::desktop_capture_links::verifies_original_pair(&capture_sources, probe)
        })),
        access.capture_links,
    ));
    let task_epochs = profile.clone();
    let tasks = TaskRepository::new(
        db.module_writer("TSK").map_err(|_| ())?,
        db.read_view(),
        sources.clone(),
        memory.clone(),
        canonical.clone(),
        access.tasks,
    ).with_outcomes(outcomes.clone(), Arc::new(move || task_epochs.policy().cache_stamp().map(|s|s.epochs).unwrap_or(Epochs { policy:0, deletion:0 })));
    let tasks = Arc::new(if let Some(work) = profile.published_work() {
        tasks.with_published_recovery(work.tasks.clone())
    } else {
        tasks
    });
    let reader = profile.clone();
    let report_read = procedure_read.clone();
    let reports = ReportRepository::new(
            db.module_writer("RPT").map_err(|_| ())?,
            db.read_view(),
            sources.clone(),
            Arc::new(move |_, scope, epochs| {
                crate::cleanup_scope::permits(reader.identity().profile)
                    || report_read(scope, epochs)
            }),
        )
        .map_err(|_| ())?
        .with_lifecycle_authority(authority.clone())
        .with_write_authority(access.report_write);
    let reports = Arc::new(if let Some(work) = profile.published_work() {
        reports.with_published_recovery(work.reports.clone())
    } else {
        reports
    });
    let execution = Arc::new(
        ExecutionRuntime::open_metadata(
            db.module_writer("EXE").map_err(|_| ())?,
            db.read_view(),
            Arc::new(now),
            Arc::new(|_| {}),
        )
        .map_err(|_| ())?,
    );
    let artifacts = Arc::new(ArtifactStore::new(
        db.module_writer("EXE").map_err(|_| ())?,
        db.read_view(),
        Arc::new(now),
    ));
    let method_profile = profile.identity().profile;
    let restored_outcomes = outcomes.clone();
    let examples = Arc::new(
        ExampleRepository::new(
            db.module_writer("PRC").map_err(|_| ())?,
            db.read_view(),
            sources.clone(),
            access.procedures,
            Arc::new(move |input| {
                crate::cleanup_scope::permits(method_profile)
                    || example_read(&input.use_scope, &input.epochs)
            }),
            Arc::new(now),
        )
        .with_restored_event_gate(Arc::new(move |id, epochs| {
            restored_outcomes
                .event(id, &memoweave_policy::UseScope::LongTerm, epochs)
                .is_ok()
        })),
    );
    let methods = Arc::new(MethodRepository::new(
        db.module_writer("PRC").map_err(|_| ())?,
        db.read_view(),
        examples.clone(),
        sources.clone(),
        Arc::new(move |_, scope, epochs| {
            crate::cleanup_scope::permits(method_profile) || procedure_read(scope, epochs)
        }),
        Arc::new(now),
    ));
    Ok(LifecycleModules {
        sources,
        canonical,
        memory,
        identities,
        enrollment,
        episodes,
        outcomes,
        context,
        lexical,
        semantic,
        tasks,
        reports,
        execution,
        artifacts,
        examples,
        methods,
    })
}
