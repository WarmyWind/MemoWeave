//! Root registers actual module owners, never marker/no-op participants.
use memoweave_domain::ports::*;
use memoweave_execution::{ArtifactStore, ExecutionLifecyclePort, ExecutionRuntime};
use memoweave_identity::{
    enrollment::EnrollmentStore, lifecycle::IdentityLifecyclePort, revisions::IdentityStore,
};
use memoweave_ingestion::{SourceLifecyclePort, SourceStore};
use memoweave_lifecycle::{DerivedType, LifecycleError, ParticipantRegistry};
use memoweave_memory::MemoryRepository;
use memoweave_procedures::{ExampleRepository, MethodRepository, lifecycle::ProcedureLifecycle};
use memoweave_reporting::ReportRepository;
use memoweave_retrieval::{FulltextIndex, lifecycle::RetrievalLifecycle, semantic::SemanticIndex};
use memoweave_tasks::{TaskLifecyclePort, TaskRepository};
use memoweave_understanding::{
    context::ContextTracker, lifecycle::UnderstandingLifecycle, outcomes::OutcomeStore,
    work_threads::EpisodeStore,
};
use std::sync::Arc;

pub type LifecycleAuthority = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
/// Trusted Rust owners. No Deserialize/IPC constructor and no storage SQL here.
pub struct LifecycleModules {
    pub sources: Arc<SourceStore>,
    pub canonical: Arc<memoweave_ingestion::canonical_links::CanonicalLinks>,
    pub memory: Arc<MemoryRepository>,
    pub identities: Arc<IdentityStore>,
    pub enrollment: Arc<EnrollmentStore>,
    pub episodes: Arc<EpisodeStore>,
    pub outcomes: Arc<OutcomeStore>,
    pub context: Arc<ContextTracker>,
    pub lexical: Arc<FulltextIndex>,
    pub semantic: Arc<SemanticIndex>,
    pub tasks: Arc<TaskRepository>,
    pub reports: Arc<ReportRepository>,
    pub execution: Arc<ExecutionRuntime>,
    pub artifacts: Arc<ArtifactStore>,
    pub examples: Arc<ExampleRepository>,
    pub methods: Arc<MethodRepository>,
}
pub struct RegisteredLifecycle {
    pub registry: Arc<ParticipantRegistry>,
    pub(crate) retrieval: Arc<RetrievalLifecycle>,
    pub(crate) procedures: Arc<ProcedureLifecycle>,
    pub(crate) identity: Arc<IdentityLifecyclePort>,
    pub(crate) execution: Arc<ExecutionLifecyclePort>,
    /// Portable projection revisions must be prepared BEFORE capturing the
    /// export manifest memory_seq. Collection itself remains read-only.
    pub understanding: Arc<UnderstandingLifecycle>,
}
impl LifecycleModules {
    pub fn register(
        &self,
        authority: LifecycleAuthority,
    ) -> Result<RegisteredLifecycle, LifecycleError> {
        self.register_inner(authority, None)
    }
    pub(crate) fn register_for_profile(
        &self,
        authority: LifecycleAuthority,
        profile: uuid::Uuid,
        cleanup: LifecycleAuthority,
    ) -> Result<RegisteredLifecycle, LifecycleError> {
        self.register_inner(authority, Some((profile, cleanup)))
    }
    fn register_inner(
        &self,
        authority: LifecycleAuthority,
        profile: Option<(uuid::Uuid, LifecycleAuthority)>,
    ) -> Result<RegisteredLifecycle, LifecycleError> {
        let und = Arc::new(
            UnderstandingLifecycle::new(
                self.episodes.clone(),
                self.outcomes.clone(),
                self.context.clone(),
            )
            .with_authority(authority.clone()),
        );
        let retrieval = Arc::new(
            RetrievalLifecycle::new(self.lexical.clone(), self.semantic.clone())
                .with_authority(authority.clone()),
        );
        let procedures = Arc::new(ProcedureLifecycle::new(
            self.examples.clone(),
            self.methods.clone(),
            authority.clone(),
        ));
        let identity = Arc::new(IdentityLifecyclePort {
            identities: self.identities.clone(),
            enrollment: self.enrollment.clone(),
            gate: authority.clone(),
        });
        let execution = Arc::new(ExecutionLifecyclePort::new(
            self.execution.clone(),
            self.artifacts.clone(),
            authority.clone(),
            crate::lifecycle_impact::execution_impact(self.sources.clone()),
        ));
        let ports: Vec<Arc<dyn LifecycleParticipant>> = vec![
            Arc::new(SourceLifecyclePort::new(
                self.sources.clone(),
                authority.clone(),
            )),
            self.memory.clone(),
            identity.clone(),
            und.clone(),
            retrieval.clone(),
            Arc::new(TaskLifecyclePort {
                tasks: self.tasks.clone(),
                gate: authority.clone(),
            }),
            self.reports.clone(),
            execution.clone(),
            procedures.clone(),
        ];
        let mut registry = ParticipantRegistry::default();
        for port in ports {
            if let Some((profile, cleanup)) = &profile {
                registry.register(Arc::new(crate::cleanup_scope::ScopedParticipant {
                    inner: port,
                    profile: *profile,
                    authority: cleanup.clone(),
                }))?;
            } else {
                registry.register(port)?;
            }
        }
        // MEM/RPT authority is installed when constructing their actual owning
        // repositories. Missing gates or migrations fail this registration.
        for (name, owner, binary) in [
            ("source.records", "ING", true),
            ("memory.claims", "MEM", false),
            ("identity.local_profile", "IDN", true),
            ("work.episode-and-outcome", "UND", false),
            ("retrieval.rebuildable_index", "RET", false),
            ("task.records", "TSK", false),
            ("report.documents", "RPT", false),
            ("execution.local_runs", "EXE", false),
            ("procedure.knowledge", "PRC", false),
        ] {
            registry.enable_persistent_type(DerivedType {
                name: name.into(),
                owner,
                includes_original_binary: binary,
            })?;
        }
        Ok(RegisteredLifecycle {
            registry: Arc::new(registry),
            retrieval,
            procedures,
            identity,
            execution,
            understanding: und,
        })
    }
}
