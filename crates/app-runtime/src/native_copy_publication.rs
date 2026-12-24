//! Native Pi file proofs enter the existing ING/UND SavedCopy registrar. Input
//! scopes are retained; ambiguous or expired input never becomes a stage event.
use crate::{
    artifact_admission::ArtifactAdmission,
    artifact_registration::*,
    profile::LocalProfile,
    temporary_runs::TemporaryRuns,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_agent_host::ToolError;
use memoweave_domain::*;
use memoweave_execution::{
    OutputFormat,
    copy_proof::{CopyRegistration, VerifiedCopy, bind_copy},
    handoff::*,
};
use memoweave_ingestion::*;
use memoweave_lifecycle::retention::*;
use memoweave_policy::{Channel, Resource, Stage, UseScope};
use memoweave_retrieval::{ContextPackage, QueryMode, SelectedEvidence, TokenMeasure};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(crate) struct CopyInputs {
    pub project: Option<EntityId>,
    pub native_input_binding_sha256: String,
    pub session: RunId,
    pub turn: RunId,
    pub query_revision: u32,
    pub question: String,
    pub epochs: Epochs,
    pub references: Vec<(EvidenceRef, UseScope)>,
    pub untracked_window: bool,
}
pub(crate) type CopyPublication = memoweave_desktop::BuiltinCopyPublication;
pub(crate) fn pending(code: &str) -> CopyPublication {
    CopyPublication {
        registration_timing: None,
        state: "pending".into(),
        work_event: None,
        source: None,
        temporary: false,
        code: Some(code.into()),
    }
}
pub(crate) struct NativeCopyServices {
    pub registrar: ArtifactRegistrationServices,
    pub admission: Arc<ArtifactAdmission>,
    pub temporary: Arc<TemporaryRuns>,
    pub works: Arc<RootWorkRegistry>,
}
pub(crate) struct NativeCopyPublisher {
    profile: Arc<LocalProfile>,
    services: NativeCopyServices,
    registrar: RootArtifactRegistrar,
    owned_scopes: Mutex<BTreeMap<RunId, RunId>>,
}
impl NativeCopyPublisher {
    pub fn new(profile: Arc<LocalProfile>, services: NativeCopyServices) -> Arc<Self> {
        let access = profile.clone();
        let temporary = services.temporary.clone();
        let admission = services.admission.clone();
        let sources = services.registrar.sources.clone();
        let registrar = RootArtifactRegistrar::new(
            ArtifactRegistrationServices {
                sources: services.registrar.sources.clone(),
                memory: services.registrar.memory.clone(),
                episodes: services.registrar.episodes.clone(),
                outcomes: services.registrar.outcomes.clone(),
                tasks: None,
                proofs: services.registrar.proofs.clone(),
            },
            profile.identity().device,
            profile.identity().owner,
            Arc::new(move |input| {
                access
                    .policy()
                    .cache_stamp()
                    .is_ok_and(|s| s.epochs == input.context.epochs)
                    && match input.context.use_scope {
                        UseScope::LongTerm => {
                            access.memory_allowed(Stage::Persist)
                                && access.memory_allowed(Stage::QueryDisplay)
                        }
                        UseScope::RunOnly { run_id } => temporary.allows(run_id),
                    }
                    && admission.registration(input.proof, input.context)
                    && input.context.evidence.iter().all(|r| {
                        sources
                            .resolve_dependency(&r.reference, &input.context.use_scope)
                            .is_ok_and(|v| v.current_revision == r.reference.source_revision)
                    })
            }),
            Arc::new(crate::desktop_root::now),
        );
        Arc::new(Self {
            profile,
            services,
            registrar,
            owned_scopes: Mutex::new(BTreeMap::new()),
        })
    }
    fn retain(&self, source: &SourceRef, at: &TimeMark, epochs: &Epochs) -> Result<(), ToolError> {
        let anchor = at.utc.timestamp_millis();
        self.profile
            .retention()
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: crate::desktop_root::text_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: anchor,
                        explicit_until_ms: None,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: crate::desktop_root::binary_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: anchor,
                        explicit_until_ms: Some(anchor + 90 * 86400000),
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .map(|_| ())
            .map_err(|_| ToolError::Stale)
    }
    fn scope(&self, input: &CopyInputs) -> Result<UseScope, ToolError> {
        let mut runs = vec![];
        for (_, scope) in &input.references {
            if let UseScope::RunOnly { run_id } = scope
                && !runs.contains(run_id)
            {
                runs.push(*run_id)
            }
        }
        if input.untracked_window || runs.len() > 1 {
            return Err(ToolError::Unavailable);
        }
        if let Some(run_id) = runs.first() {
            if !self.services.temporary.allows(*run_id) {
                return Err(ToolError::Stale);
            }
            return Ok(UseScope::RunOnly { run_id: *run_id });
        }
        if !input.references.is_empty()
            && self.profile.memory_allowed(Stage::Persist)
            && self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Ok(UseScope::LongTerm);
        }
        let mut scopes = self
            .owned_scopes
            .lock()
            .map_err(|_| ToolError::Unavailable)?;
        if let Some(run) = scopes.get(&input.session) {
            if self.services.temporary.allows(*run) {
                return Ok(UseScope::RunOnly { run_id: *run });
            }
            return Err(ToolError::Stale);
        }
        let run = self
            .services
            .temporary
            .open_question()
            .map_err(|_| ToolError::Unavailable)?;
        scopes.insert(input.session, run);
        Ok(UseScope::RunOnly { run_id: run })
    }
    fn request_source(
        &self,
        input: &CopyInputs,
        scope: &UseScope,
        live: WorkGate,
    ) -> Result<EvidenceRef, ToolError> {
        let at = crate::desktop_root::now();
        let mut record = crate::question_source::record(
            &input.question,
            self.profile.identity().device,
            Resource {
                channel: Channel::TextInput,
                id: format!("copy-request:{}", input.turn),
            },
            input.turn,
            input.epochs.clone(),
            at.clone(),
            "新建副本的用户请求",
        );
        record.use_scope = scope.clone();
        record.purpose = if matches!(scope, UseScope::LongTerm) {
            ImportPurpose::Background
        } else {
            ImportPurpose::ThisRun
        };
        if matches!(scope, UseScope::RunOnly { .. }) {
            crate::question_source::publish(
                &self.services.registrar.sources,
                record,
                &input.question,
                &|r| {
                    self.services.temporary.admit_source(r).map_err(|_| {
                        memoweave_desktop::error("copy_scope_changed", "本次副本的记录范围已变化。")
                    })
                },
                &*live,
            )
            .map_err(|_| ToolError::Stale)
        } else {
            Err(ToolError::Stale)
        }
    }
    pub fn publish(
        &self,
        proof: &VerifiedCopy,
        id: RunId,
        format: OutputFormat,
        input: CopyInputs,
        live: WorkGate,
    ) -> CopyPublication {
        if input.untracked_window {
            return pending("window_input_not_registered");
        }
        if !live() {
            return pending("input_changed");
        }
        // Operation-local decoded text; ING still checks current revisions,
        // retention and policy on every resolve. No new authority or cache.
        let mut pinned = vec![];
        let mut seen = vec![];
        for (reference, scope) in &input.references {
            if seen.len() >= 8 {
                break;
            }
            if seen
                .iter()
                .any(|(source, stored)| source == &reference.source && stored == scope)
            {
                continue;
            }
            if !live() {
                return pending("input_changed");
            }
            match self.services.registrar.sources.read_snapshot(
                &reference.source,
                &reference.source_revision,
                scope,
            ) {
                Ok(guard) => {
                    seen.push((reference.source.clone(), scope.clone()));
                    pinned.push(guard);
                }
                Err(_) => return pending("input_dependency_unavailable"),
            }
        }
        match self.publish_inner(proof, id, format, input, live) {
            Ok(v) => v,
            Err(_) => pending("publication_unconfirmed"),
        }
    }
    fn publish_inner(
        &self,
        proof: &VerifiedCopy,
        id: RunId,
        format: OutputFormat,
        input: CopyInputs,
        live: WorkGate,
    ) -> Result<CopyPublication, ToolError> {
        let scope = self.scope(&input)?;
        let source_request = if input.references.is_empty() {
            Some(self.request_source(&input, &scope, live.clone())?)
        } else {
            None
        };
        let mut refs = input.references;
        if let Some(source_request) = source_request {
            refs.push((source_request, scope.clone()));
        }
        let mut evidence = vec![];
        for (reference, stored_scope) in refs {
            if evidence
                .iter()
                .any(|e: &SelectedEvidence| e.reference == reference)
            {
                continue;
            }
            if !matches!((&stored_scope, &scope), (UseScope::LongTerm, _)) && stored_scope != scope
            {
                return Err(ToolError::Stale);
            }
            let resolved = self
                .services
                .registrar
                .sources
                .resolve(&reference, &stored_scope)
                .map_err(|_| ToolError::Stale)?;
            if resolved.current_revision != reference.source_revision {
                return Err(ToolError::Stale);
            }
            evidence.push(SelectedEvidence {canonical_group:format!("native-copy-input:{}",reference.source.idempotency_key()),reference,exact_text:resolved.exact_text,uncertainty:Some("Input/deletion dependency; not independent support or proof of business completion.".into())});
        }
        if evidence.len() > 256 {
            return Err(ToolError::Unavailable);
        }
        let at = crate::desktop_root::now();
        let mut until = at.clone();
        until.utc += chrono::Duration::minutes(5);
        let context = ContextPackage {
            schema_version: 1,
            package_id: id,
            query_id: input.turn,
            query_revision: input.query_revision,
            mode: QueryMode::Current,
            goal: input.question,
            project: input.project,
            facts: vec![],
            work_events: vec![],
            evidence,
            gaps: vec![],
            conflicts: vec![],
            token_measure: TokenMeasure::Unknown,
            created_at: at.clone(),
            expires_at: until,
            epochs: input.epochs,
            memory_seq: self
                .profile
                .storage()
                .memory_seq()
                .map_err(|_| ToolError::Unavailable)?,
            use_scope: scope.clone(),
            temporal_basis: None,
        };
        let artifact = EntityId::try_from(id.as_uuid()).map_err(|_| ToolError::Unavailable)?;
        let run = match scope {
            UseScope::RunOnly { run_id } => run_id,
            UseScope::LongTerm => input.session,
        };
        let bound = bind_copy(
            proof,
            CopyRegistration {
                native_input_binding_sha256: Some(&input.native_input_binding_sha256),
                artifact,
                run,
                action: id,
                context: &context,
                scope_revision: RevisionRef {
                    entity_id: EntityId::try_from(input.session.as_uuid())
                        .map_err(|_| ToolError::Unavailable)?,
                    revision_id: RevisionId::try_from(input.turn.as_uuid())
                        .map_err(|_| ToolError::Unavailable)?,
                    number: u64::from(input.query_revision),
                },
                root_resource: Resource {
                    channel: Channel::OutputDirectory,
                    id: format!("pi-exports-{}", input.session),
                },
                format,
                created_at: at.clone(),
            },
            &*live,
        )
        .map_err(|_| ToolError::Stale)?;
        let _permit = self
            .services
            .admission
            .enter(
                &bound,
                &context,
                self.profile.identity().device,
                live.clone(),
            )
            .map_err(|_| ToolError::Stale)?;
        if matches!(scope, UseScope::LongTerm) {
            self.retain(
                &SourceRef {
                    device_id: self.profile.identity().device,
                    stream_id: StreamId::try_from(artifact.as_uuid())
                        .map_err(|_| ToolError::Unavailable)?,
                    sequence: 1,
                },
                &at,
                &context.epochs,
            )?;
        }
        self.services
            .works
            .execute(scope.clone(), live.clone(), |work| {
                self.registrar.register(
                    ArtifactRegistrationInput {
                        proof: &bound,
                        bytes: proof.bytes(),
                        context: &context,
                        citation_bindings: &BTreeMap::new(),
                        task: PreparationTask::Unlinked,
                    },
                    &|| work.is_live(),
                )
            })
            .map_err(|_| ToolError::Stale)?
            .map(|r| CopyPublication {
                registration_timing: None,
                state: "saved_copy".into(),
                work_event: Some(r.saved_work_event),
                source: Some(r.source),
                temporary: matches!(scope, UseScope::RunOnly { .. }),
                code: None,
            })
            .map_err(|_| ToolError::Unavailable)
    }
    pub fn close(&self, session: RunId) -> bool {
        let scope = self
            .owned_scopes
            .lock()
            .ok()
            .and_then(|mut s| s.remove(&session));
        scope.is_none_or(|r| self.services.temporary.close(r).is_ok())
    }
    pub fn close_all(&self) {
        let sessions = self
            .owned_scopes
            .lock()
            .map(|s| s.keys().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        for session in sessions {
            let _ = self.close(session);
        }
    }
}
