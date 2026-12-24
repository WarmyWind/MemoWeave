//! Local BGE generation assembly and per-attempt query providers. RET remains
//! the sole owner of vector rows and lifecycle cleanup.
use crate::{
    desktop_semantic_admission::{
        LocalIndexBuild, SemanticAdmission, semantic_catalog, semantic_documents,
    },
    lifecycle_registry::LifecycleModules,
    profile::LocalProfile,
    work_registry::{RootWorkRegistry, WorkGate, WorkPermit},
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_job_runtime::*;
use memoweave_model_gateway::*;
use memoweave_policy::{PolicyCacheStamp, Stage, UseScope};
use memoweave_retrieval::{
    QueryMode,
    context_builder::BuildRequest,
    hybrid::{HybridQuery, HybridResult, HybridSearch},
    index_generation::*,
    semantic::*,
};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
fn failed() -> UiError {
    error(
        "semantic_unavailable",
        "本机语义索引尚未完成或当前资料不可用。",
    )
}
fn hash(v: &impl serde::Serialize) -> Result<String, UiError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(|_| failed())?)
    ))
}
pub(crate) struct DesktopSemantic {
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    index: Arc<SemanticIndex>,
    works: Arc<RootWorkRegistry>,
    admission: Arc<SemanticAdmission>,
    jobs: Arc<JobRuntime>,
    component: Mutex<(&'static str, Option<Arc<LocalProvider>>)>,
    serial: Mutex<()>,
    active: Mutex<Option<Arc<AtomicBool>>>,
    auto_scheduled: AtomicBool,
}
impl DesktopSemantic {
    pub fn new(
        profile: Arc<LocalProfile>,
        modules: &LifecycleModules,
        works: Arc<RootWorkRegistry>,
        admission: Arc<SemanticAdmission>,
        _temporary: Arc<crate::temporary_runs::TemporaryRuns>,
    ) -> Result<Arc<Self>, UiError> {
        let jobs = Arc::new(
            JobRuntime::new(
                profile
                    .storage()
                    .module_writer("STO")
                    .map_err(|_| failed())?,
                profile.storage().read_view(),
                2,
                600000,
            )
            .map_err(|_| failed())?,
        );
        Ok(Arc::new(Self {
            profile,
            sources: modules.sources.clone(),
            index: modules.semantic.clone(),
            works,
            admission,
            jobs,
            component: Mutex::new(("not_configured", None)),
            serial: Mutex::new(()),
            active: Mutex::new(None),
            auto_scheduled: AtomicBool::new(false),
        }))
    }
    fn begin_setup(&self, root: &Path, python: &Path) -> Result<(), UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(error(
                "invalid_arguments",
                "语义检索组件需使用本地绝对位置。",
            ));
        }
        let mut slot = self.component.lock().map_err(|_| failed())?;
        if slot.0 != "not_configured" {
            return Err(failed());
        }
        slot.0 = "checking";
        Ok(())
    }
    fn open(root: &Path, python: PathBuf) -> Result<Arc<LocalProvider>, UiError> {
        let local = LocalProvider::open(config_for_install(root, python, "embedding"))
            .map_err(|_| failed())?;
        VectorSpace::from_manifest(local.manifest()).map_err(|_| failed())?;
        Ok(Arc::new(local))
    }
    fn install(&self, result: Result<Arc<LocalProvider>, UiError>) -> Result<(), UiError> {
        let mut slot = self.component.lock().map_err(|_| failed())?;
        match result {
            Ok(local) => {
                *slot = ("ready", Some(local));
                Ok(())
            }
            Err(e) => {
                *slot = ("failed", None);
                Err(e)
            }
        }
    }
    pub fn configure(&self, root: &Path, python: PathBuf) -> Result<(), UiError> {
        self.begin_setup(root, &python)?;
        self.install(Self::open(root, python))
    }
    pub fn start(self: &Arc<Self>, root: PathBuf, python: PathBuf) -> Result<(), UiError> {
        self.begin_setup(&root, &python)?;
        let own = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("semantic-component-validation".into())
            .spawn(move || {
                let opened = Self::open(&root, python);
                if let Some(owner) = own.upgrade() {
                    if owner.install(opened).is_ok() {
                        owner.schedule_auto_sync();
                    }
                }
            })
            .is_err()
        {
            self.component.lock().map_err(|_| failed())?.0 = "failed";
            return Err(failed());
        }
        Ok(())
    }
    pub fn is_indexed(&self) -> bool {
        self.profile.memory_allowed(Stage::QueryDisplay)
            && self
                .component
                .lock()
                .ok()
                .and_then(|s| s.1.clone())
                .is_some_and(|p| {
                    self.index
                        .active(&UseScope::LongTerm)
                        .is_ok_and(|g| g.plan.space.model_identity == p.model_identity())
                        && self.index.has_vectors(&UseScope::LongTerm).unwrap_or(false)
                })
    }

    /// Immediately reactivate a fresh semantic generation over remaining sources after
    /// single-source deletion by reusing already-computed embeddings (takes ~15ms, zero model calls).
    pub fn refresh_after_deletion(self: &Arc<Self>) {
        let ready = self
            .component
            .lock()
            .ok()
            .is_some_and(|s| s.0 == "ready" && s.1.is_some());
        if !ready
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
            || self.works.is_draining().unwrap_or(true)
        {
            return;
        }
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return;
        };
        let gate: WorkGate = Arc::new(|| true);
        let Ok(snapshot) = self.catalog(&gate) else {
            return;
        };
        if !snapshot.complete || snapshot.references.is_empty() {
            return;
        }
        if self.rebuild(RunId::new(), stamp.epochs.policy).is_err() {
            self.schedule_auto_sync();
        }
    }

    pub fn schedule_auto_sync(self: &Arc<Self>) {
        if self.auto_scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let own = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("semantic-auto-sync".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                let Some(owner) = own.upgrade() else {
                    return;
                };
                owner.auto_scheduled.store(false, Ordering::Release);
                let model_identity = owner
                    .component
                    .lock()
                    .ok()
                    .and_then(|s| (s.0 == "ready").then_some(s.1.as_ref().map(|p| p.model_identity().to_owned())).flatten());
                let Some(identity) = model_identity else {
                    return;
                };
                if !owner.profile.memory_allowed(Stage::Persist)
                    || !owner.profile.memory_allowed(Stage::QueryDisplay)
                    || owner.works.is_draining().unwrap_or(true)
                    || owner.active.lock().map(|a| a.is_some()).unwrap_or(true)
                {
                    return;
                }
                let Ok(stamp) = owner.profile.policy().cache_stamp() else {
                    return;
                };
                let gate: WorkGate = Arc::new(|| true);
                let Ok(snapshot) = owner.catalog(&gate) else {
                    return;
                };
                if !snapshot.complete || snapshot.references.is_empty() {
                    return;
                }
                let Ok(documents) = semantic_documents(&snapshot) else {
                    return;
                };
                let Ok(manifest) = generation_manifest(&documents) else {
                    return;
                };
                if owner.index.active(&UseScope::LongTerm).is_ok_and(|g| {
                    g.plan.space.model_identity == identity
                        && g.plan.expected_manifest_sha256 == manifest
                }) {
                    return;
                }
                let _ = owner.rebuild(RunId::new(), stamp.epochs.policy);
            })
            .is_err()
        {
            self.auto_scheduled.store(false, Ordering::Release);
        }
    }

    pub fn status(&self) -> Result<DesktopView, UiError> {
        let (model_state, provider) = {
            let slot = self.component.lock().map_err(|_| failed())?;
            (slot.0.to_owned(), slot.1.clone())
        };
        let building = self.active.lock().map_err(|_| failed())?.is_some();
        let memory = self.profile.memory_allowed(Stage::QueryDisplay);
        let ready = model_state == "ready";
        let indexed = memory
            && provider.is_some_and(|p| {
                self.index
                    .active(&UseScope::LongTerm)
                    .is_ok_and(|g| g.plan.space.model_identity == p.model_identity())
                    && self.index.has_vectors(&UseScope::LongTerm).unwrap_or(false)
            });
        Ok(DesktopView::SemanticStatus {
            model_state,
            indexed,
            building,
            can_rebuild: ready
                && memory
                && self.profile.memory_allowed(Stage::Persist)
                && !building
                && !self.works.is_draining().map_err(|_| failed())?,
        })
    }
    pub fn cancel(&self) -> Result<bool, UiError> {
        if let Some(signal) = self.active.lock().map_err(|_| failed())?.as_ref() {
            signal.store(true, Ordering::Release);
        } else {
            return Ok(false);
        }
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            if self.active.lock().map_err(|_| failed())?.is_none() {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(true)
    }
    fn catalog(&self, live: &WorkGate) -> Result<TextCatalog, UiError> {
        semantic_catalog(&self.sources, live).map_err(|_| failed())
    }
    pub fn rebuild(
        self: &Arc<Self>,
        request: RunId,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let _serial = self
            .serial
            .try_lock()
            .map_err(|_| error("semantic_busy", "语义索引正在更新，请等待当前处理结束。"))?;
        let local = self
            .component
            .lock()
            .map_err(|_| failed())?
            .1
            .clone()
            .ok_or_else(|| error("semantic_not_ready", "本机语义检索组件尚未就绪。"))?;
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if stamp.epochs.policy != expected_policy
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error("settings_changed", "请开启工作记忆并刷新授权状态。"));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        *self.active.lock().map_err(|_| failed())? = Some(cancelled.clone());
        struct Clear<'a>(&'a DesktopSemantic);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut a) = self.0.active.lock() {
                    *a = None;
                }
            }
        }
        let _clear = Clear(self);
        let profile = self.profile.clone();
        let current = stamp.clone();
        let began = Instant::now();
        let base: WorkGate = Arc::new(move || {
            !cancelled.load(Ordering::Acquire)
                && began.elapsed() < Duration::from_secs(600)
                && profile.policy().cache_is_current(&current)
                && profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
        });
        self.works
            .execute(UseScope::LongTerm, base.clone(), |work| {
                let start = Instant::now();
                let snapshot = self.catalog(&base)?;
                if !snapshot.complete {
                    return Err(error(
                        "semantic_catalog_too_large",
                        "当前文字目录超过本轮索引上限，请先缩小资料范围。",
                    ));
                }
                if snapshot.references.is_empty() {
                    return Err(error(
                        "semantic_no_text",
                        "当前没有获准且已解析的长期文字，待识别资料尚不能建立语义索引。",
                    ));
                }
                let documents = semantic_documents(&snapshot)?;
                let first = self
                    .sources
                    .current(&documents[0].reference.source, &UseScope::LongTerm)
                    .map_err(|_| failed())?;
                let space = VectorSpace::from_manifest(local.manifest()).map_err(|_| failed())?;
                let wall = chrono::Utc::now().timestamp_millis();
                let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || {
                    wall.saturating_add(start.elapsed().as_millis().min(i64::MAX as u128) as i64)
                });
                let spec = JobSpec {
                    schema_version: 1,
                    kind: "ret.semantic.rebuild".into(),
                    source: first.source.clone(),
                    input_revision: first.revision.clone(),
                    epochs: stamp.epochs.clone(),
                    model_identity: space.model_identity.clone(),
                    scope_fingerprint: hash(&serde_json::json!([
                        request,
                        stamp.epochs,
                        snapshot.manifest_sha256,
                        space
                    ]))?,
                    input_hash: snapshot.manifest_sha256.clone(),
                    max_retries: 0,
                    retry_mode: RetryMode::Never,
                };
                let id = self
                    .jobs
                    .enqueue(spec.clone(), Priority::Interactive, clock())
                    .map_err(|_| failed())?;
                let info = self.jobs.inspect(id).map_err(|_| failed())?;
                if info.state == JobState::Succeeded {
                    let receipt: SemanticBuildReceipt =
                        serde_json::from_value(info.result.ok_or_else(failed)?)
                            .map_err(|_| failed())?;
                    return Ok(DesktopView::SemanticRebuilt { receipt });
                }
                let exact = serde_json::to_value(&spec).map_err(|_| failed())?;
                let lease = self
                    .jobs
                    .claim_job(id, clock(), |s| {
                        base() && serde_json::to_value(s).is_ok_and(|v| v == exact)
                    })
                    .map_err(|_| failed())?
                    .ok_or_else(failed)?;
                if lease.job_id != id {
                    let _ = self.jobs.cancel(lease.job_id);
                    return Err(failed());
                }
                struct Release<'a> {
                    jobs: &'a JobRuntime,
                    lease: Lease,
                    done: bool,
                }
                impl Drop for Release<'_> {
                    fn drop(&mut self) {
                        if !self.done {
                            let _ = self.jobs.cancel(self.lease.job_id);
                            let _ = self.jobs.acknowledge_cancel(&self.lease);
                        }
                    }
                }
                let mut release = Release {
                    jobs: &self.jobs,
                    lease: lease.clone(),
                    done: false,
                };
                let jobs = self.jobs.clone();
                let active = lease.clone();
                let now = clock.clone();
                let parent = base.clone();
                let alive = work.clone();
                let live: WorkGate = Arc::new(move || {
                    alive.is_live()
                        && parent()
                        && jobs
                            .permits(&active, now(), |s| {
                                s.kind == "ret.semantic.rebuild"
                                    && s.epochs == active.spec.epochs
                                    && s.model_identity == active.spec.model_identity
                            })
                            .unwrap_or(false)
                });
                let plan = GenerationPlan {
                    generation: RunId::new(),
                    space,
                    expected_documents: documents.len() as u64,
                    expected_manifest_sha256: generation_manifest(&documents)
                        .map_err(|_| failed())?,
                    use_scope: UseScope::LongTerm,
                    processing_epochs: stamp.epochs.clone(),
                };
                let reuse_unchanged = true;
                let allowed = live.clone();
                let own = self.clone();
                let original = snapshot.manifest_sha256.clone();
                let vectors = self
                    .admission
                    .build_local(LocalIndexBuild {
                        index: &self.index,
                        plan: &plan,
                        documents: &documents,
                        model: local,
                        job: id,
                        cancel: work.cancellation_signal(),
                        live,
                        catalog_current: Arc::new(move || {
                            own.catalog(&allowed)
                                .is_ok_and(|c| c.complete && c.manifest_sha256 == original)
                        }),
                        reuse_unchanged,
                    })
                    .map_err(|_| failed())?;
                let receipt = SemanticBuildReceipt {
                    job: id,
                    generation: plan.generation,
                    sources: snapshot.sources,
                    documents: documents.len() as u64,
                    vectors,
                    pending_sources: snapshot.pending_sources,
                    partial_sources: snapshot.partial_sources,
                    elapsed_ms: start.elapsed().as_millis().min(u64::MAX as u128) as u64,
                };
                self.jobs
                    .complete(
                        &lease,
                        serde_json::to_value(&receipt).map_err(|_| failed())?,
                        clock(),
                        |_| base() && work.is_live(),
                    )
                    .map_err(|_| failed())?;
                release.done = true;
                Ok(DesktopView::SemanticRebuilt { receipt })
            })
            .map_err(|_| error("semantic_cancelled", "本机语义索引更新已停止，原资料保留。"))?
    }
    /// Local-only native retrieval. The question is admitted into an actual R1
    /// run, and all ING/RET/OPS consumers close before this port returns.
    pub fn search(
        &self,
        text: &str,
        limit: u32,
        bound: Option<memoweave_policy::PolicyCacheStamp>,
    ) -> Result<SemanticResult, UiError> {
        let stamp = match bound {
            Some(stamp) => stamp,
            None => self.profile.policy().cache_stamp().map_err(|_| failed())?,
        };
        if !(1..=100).contains(&limit) {
            return Err(failed());
        }
        let epochs = stamp.epochs.clone();
        self.with_ephemeral_query(text, stamp, Arc::new(|| true), |scope, reference, work| {
            let query = SemanticQuery {
                query: memoweave_retrieval::QuerySpec {
                    schema_version: 1,
                    query_id: RunId::new(),
                    revision: 1,
                    text: text.into(),
                    event_refs: vec![],
                    project_hint: None,
                    period: None,
                    known_at: None,
                    use_scope: UseScope::LongTerm,
                },
                operation_use_scope: Some(scope.clone()),
                input_use_scope: Some(scope),
                query_source: reference,
                processing_epochs: epochs,
                limit,
                ephemeral_query: true,
            };
            let provider = self
                .provider_for_query(&query, work.cancellation_signal(), Some(work))?
                .ok_or_else(failed)?;
            self.index
                .search(&query, provider.as_ref())
                .map_err(|_| failed())
        })
    }

    /// Run Pi's current-scope hybrid search with the configured local embedder.
    /// Keeps the ephemeral query text in-memory without writing temporary SQLCipher rows.
    pub(crate) fn search_for_agent(
        &self,
        hybrid: &HybridSearch,
        query: &HybridQuery,
        stamp: PolicyCacheStamp,
        authority: WorkGate,
    ) -> Result<HybridResult, UiError> {
        if !authority()
            || query.lexical.processing_epochs != stamp.epochs
            || !self.profile.policy().cache_is_current(&stamp)
        {
            return Err(failed());
        }
        if query.lexical.query.known_at.is_some()
            || query.lexical.query.mode() == QueryMode::PeriodEnumeration
            || self.query_worker()?.is_none()
        {
            return hybrid.search(query, None).map_err(|_| failed());
        }
        let text = &query.lexical.query.text;
        self.with_ephemeral_query(text, stamp, authority, |scope, reference, work| {
            let embedding = SemanticQuery {
                query: query.lexical.query.clone(),
                operation_use_scope: Some(scope.clone()),
                input_use_scope: Some(scope.clone()),
                query_source: reference.clone(),
                processing_epochs: query.lexical.processing_epochs.clone(),
                limit: query.lexical.limit,
                ephemeral_query: true,
            };
            let provider =
                self.provider_for_query(&embedding, work.cancellation_signal(), Some(work))?;
            let mut bound = query.clone();
            bound.operation_use_scope = Some(scope.clone());
            bound.input_use_scope = Some(scope);
            bound.query_source = Some(reference);
            bound.ephemeral_query = true;
            hybrid
                .search(&bound, provider.as_deref())
                .map_err(|_| failed())
        })
    }

    fn with_ephemeral_query<T>(
        &self,
        text: &str,
        stamp: PolicyCacheStamp,
        authority: WorkGate,
        use_query: impl FnOnce(UseScope, EvidenceRef, WorkPermit) -> Result<T, UiError>,
    ) -> Result<T, UiError> {
        if text.trim().is_empty()
            || text.len() > 16_384
            || !authority()
            || !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        let scope = UseScope::LongTerm;
        let profile = self.profile.clone();
        let live: WorkGate = Arc::new(move || {
            authority()
                && profile.memory_allowed(Stage::QueryDisplay)
                && profile.policy().cache_stamp().is_ok_and(|s| s == stamp)
        });
        let reference = EvidenceRef {
            source: SourceRef {
                device_id: self.profile.identity().device,
                stream_id: StreamId::new(),
                sequence: 1,
            },
            source_revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: text.chars().count().min(u32::MAX as usize) as u32,
            },
        };
        self.works
            .execute(scope.clone(), live, |work| {
                let result = use_query(scope, reference, work.clone())?;
                work.is_live().then_some(result).ok_or_else(failed)
            })
            .map_err(|_| failed())
            .and_then(|response| response)
    }

    pub fn query_provider(
        &self,
        request: &BuildRequest,
        cancel: Arc<AtomicBool>,
        owned: Option<WorkPermit>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, UiError> {
        if request.operation_scope != request.question_scope {
            return Err(failed());
        }
        let query = SemanticQuery {
            query: request.query.lexical.query.clone(),
            operation_use_scope: Some(request.operation_scope.clone()),
            input_use_scope: Some(request.question_scope.clone()),
            query_source: request.question.clone(),
            processing_epochs: request.query.lexical.processing_epochs.clone(),
            limit: request.query.lexical.limit,
            ephemeral_query: false,
        };
        self.provider_for_query(&query, cancel, owned)
    }

    fn query_worker(&self) -> Result<Option<(Arc<LocalProvider>, RunId)>, UiError> {
        let Some(local) = self.component.lock().map_err(|_| failed())?.1.clone() else {
            return Ok(None);
        };
        let Ok(generation) = self.index.active(&UseScope::LongTerm) else {
            return Ok(None);
        };
        if generation.plan.space.model_identity != local.model_identity()
            || !self.index.has_vectors(&UseScope::LongTerm).map_err(|_| failed())?
        {
            return Ok(None);
        }
        Ok(Some((local, generation.plan.generation)))
    }

    fn provider_for_query(
        &self,
        query: &SemanticQuery,
        cancel: Arc<AtomicBool>,
        owned: Option<WorkPermit>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, UiError> {
        if query.query.use_scope != UseScope::LongTerm {
            return Ok(None);
        }
        let Some((local, head)) = self.query_worker()? else {
            return Ok(None);
        };
        let owned = owned.ok_or_else(failed)?;
        let scope = query.operation_use_scope.clone().ok_or_else(failed)?;
        if query.input_use_scope.as_ref() != Some(&scope)
            || (!query.ephemeral_query && !matches!(scope, UseScope::RunOnly { .. }))
            || (query.ephemeral_query && scope != UseScope::LongTerm)
        {
            return Err(failed());
        }
        let check_source = !query.ephemeral_query;
        let job = query
            .query
            .query_id
            .as_uuid()
            .try_into()
            .map_err(|_| failed())?;
        let epochs = query.processing_epochs.clone();
        let question = query.query_source.clone();
        let permit = ModelJobPermit {
            job,
            epochs: epochs.clone(),
            use_scope: scope.clone(),
            inputs: vec![BoundModelInput {
                source: question.source.clone(),
                revision: question.source_revision.clone(),
            }],
        };
        let proof = serde_json::to_value(&permit).map_err(|_| failed())?;
        let profile = self.profile.clone();
        let sources = self.sources.clone();
        let index = self.index.clone();
        let provider = JobBoundLocalProvider::new(
            local,
            permit,
            cancel,
            Arc::new(move |p| {
                owned.is_live()
                    && serde_json::to_value(p).is_ok_and(|v| v == proof)
                    && profile
                        .policy()
                        .cache_stamp()
                        .is_ok_and(|s| s.epochs == epochs)
                    && profile.memory_allowed(Stage::QueryDisplay)
                    && (!check_source
                        || sources
                            .current(&question.source, &scope)
                            .is_ok_and(|s| s.revision == question.source_revision))
                    && index
                        .active(&UseScope::LongTerm)
                        .is_ok_and(|g| g.plan.generation == head)
            }),
        )
        .map_err(|_| failed())?;
        Ok(Some(Arc::new(provider)))
    }

    /// Exposes the ready local BGE embedding worker for incremental KBG manual-node embeddings.
    pub(crate) fn kb_embedder(&self) -> Option<Arc<dyn crate::kb_index::KbTextEmbedder>> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return None;
        }
        let slot = self.component.lock().ok()?;
        if slot.0 != "ready" {
            return None;
        }
        let local = slot.1.clone()?;
        Some(Arc::new(LocalProviderKbEmbedder {
            local,
            profile: self.profile.clone(),
        }))
    }
}

struct LocalProviderKbEmbedder {
    local: Arc<LocalProvider>,
    profile: Arc<LocalProfile>,
}

impl LocalProviderKbEmbedder {
    fn embed_inner(&self, texts: &[String], is_query: bool) -> Result<Vec<Vec<f32>>, String> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err("memory_disabled".into());
        }
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map(|s| s.epochs)
            .unwrap_or(Epochs {
                policy: 1,
                deletion: 1,
            });
        let req = InferenceRequest {
            schema_version: 1,
            request_id: JobId::new(),
            capability: Capability::Embedding,
            model_identity: self.local.model_identity().to_owned(),
            input_revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            source: SourceRef {
                device_id: self.profile.identity().device,
                stream_id: StreamId::new(),
                sequence: 1,
            },
            epochs,
            use_scope: UseScope::LongTerm,
            input: InferenceInput::TextBatch {
                texts: texts.to_vec(),
                is_query,
            },
        };
        let cancel = AtomicBool::new(false);
        let res = self
            .local
            .infer_checked(&req, &cancel, || self.profile.memory_allowed(Stage::QueryDisplay))
            .map_err(|e| format!("local_embed_failed: {e}"))?;
        match res.output {
            InferenceOutput::Embedding { mut vectors, .. } => {
                for v in &mut vectors {
                    crate::kb_index::l2_normalize_vec(v);
                }
                Ok(vectors)
            }
            _ => Err("unexpected_embedding_output".into()),
        }
    }
}

impl crate::kb_index::KbTextEmbedder for LocalProviderKbEmbedder {
    fn model_id(&self) -> &str {
        self.local.model_identity()
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        self.embed_inner(texts, false)
    }
    fn embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        self.embed_inner(&[query.to_owned()], true)?
            .into_iter()
            .next()
            .ok_or_else(|| "empty_query_embedding".to_owned())
    }
}
