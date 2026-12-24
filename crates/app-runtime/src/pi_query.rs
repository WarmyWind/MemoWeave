//! Native per-question scope. A model can refine search text, never this scope.
use crate::{desktop_llm::DesktopLlm, profile::LocalProfile, work_registry::WorkGate};
use memoweave_agent_host::{ParameterKind, ToolError};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_domain::calendar::occurrence_day;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver, SourceStore};
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_policy::session_permissions::ToolImpact;
use memoweave_retrieval::{
    FulltextHit, FulltextQuery, QuerySpec, context_builder::ContextBuilder, hybrid::*,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(crate) struct BoundEvent {
    pub id: EntityId,
    pub version: String,
    pub label: String,
    pub work_event: bool,
    pub sources: Vec<(SourceRef, String)>,
}
pub(crate) type EventResolver = Arc<dyn Fn(EntityId) -> Result<BoundEvent, UiError> + Send + Sync>;
pub(crate) struct PiQueryServices {
    pub profile: Arc<LocalProfile>,
    pub llm: Arc<DesktopLlm>,
    pub sources: Arc<SourceStore>,
    pub memory: Arc<MemoryRepository>,
    pub outcomes: Arc<memoweave_understanding::outcomes::OutcomeStore>,
    pub tasks: Arc<memoweave_tasks::TaskRepository>,
    pub methods: Arc<memoweave_procedures::MethodRepository>,
    pub hybrid: Arc<HybridSearch>,
    pub semantic: Arc<crate::desktop_semantic::DesktopSemantic>,
    pub related: Arc<memoweave_retrieval::related_content::RelatedContentReader>,
    pub projects: Arc<ContextBuilder>,
    pub events: EventResolver,
}
#[derive(Clone)]
pub(crate) struct QuestionScope {
    pub turn: RunId,
    pub revision: u64,
    pub choice: BuiltinScopeChoice,
    pub events: Vec<BoundEvent>,
    pub label: String,
    pub read_only: bool,
    pub replay: bool,
    pub method_requested: bool,
    pub method: Option<Arc<crate::pi_method_input::AppliedMethod>>,
}
impl QuestionScope {
    pub fn permits_preparation_lookup(&self) -> bool {
        !self.replay && (!self.read_only || self.method_requested)
            && !matches!(self.choice, BuiltinScopeChoice::General)
    }
    pub fn permits_method_lookup(&self) -> bool {
        self.method.is_none() && self.permits_preparation_lookup()
    }
}
struct Proof {
    query: HybridQuery,
    result: HybridResult,
    references: Vec<EvidenceRef>,
    graph: crate::pi_recall_graph::RecallGraph,
}
struct MethodProof {
    turn: RunId,
    query_revision: u64,
    revision: RevisionRef,
    epochs: Epochs,
    references: Vec<EvidenceRef>,
    option: Option<BuiltinMethodOption>,
    entities: Vec<RevisionRef>,
}
pub(crate) struct RecallResult {
    pub hits: Vec<FulltextHit>,
    pub context: Value,
    pub gaps: Vec<String>,
    pub quoted_sources: BTreeSet<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemorySearch {
    pub query: String,
    #[serde(default)]
    pub facets: Vec<String>,
    #[serde(default)]
    pub scan_evidence: bool,
}

impl MemorySearch {
    const MAX_FACETS: usize = 2;
    const MAX_FACET_BYTES: usize = 512;

    pub(crate) fn parse(value: &Value) -> Result<Self, ToolError> {
        let mut request: Self = serde_json::from_value(value.clone()).map_err(|_| ToolError::Invalid)?;
        if request.query.trim().is_empty() || request.query.len() > 8192
            || request.facets.len() > Self::MAX_FACETS
            || request.facets.iter().any(|facet| facet.trim().is_empty() || facet.len() > Self::MAX_FACET_BYTES)
        {
            return Err(ToolError::Invalid);
        }
        let mut seen = HashSet::from([request.query.trim().to_lowercase()]);
        request.facets.retain(|facet| seen.insert(facet.trim().to_lowercase()));
        Ok(request)
    }

    pub(crate) fn parameters() -> ParameterKind {
        ParameterKind::Structured {
            schema: json!({"type":"object", "properties":{
                "query":{"type":"string", "minLength":1, "maxLength":8192},
                "facets":{"type":"array", "maxItems":Self::MAX_FACETS,
                    "items":{"type":"string", "minLength":1, "maxLength":Self::MAX_FACET_BYTES}},
                "scan_evidence":{"type":"boolean", "description":"Return more scoped original excerpts for locating evidence before answering a multi-part question."}
            }, "required":["query"], "additionalProperties":false}),
            validate: Arc::new(|value| Self::parse(value).is_ok()),
        }
    }
}
pub(crate) struct PiQuery {
    services: Mutex<Option<Arc<PiQueryServices>>>,
    scope: Mutex<Option<QuestionScope>>,
    proofs: Mutex<Vec<Proof>>,
    methods: Mutex<Vec<MethodProof>>,
}
fn stale() -> UiError {
    error(
        "builtin_query_scope_changed",
        "本次问题的关联范围或来源已变化，请刷新后重试。",
    )
}
impl PiQuery {
    pub fn new(services: Option<Arc<PiQueryServices>>) -> Arc<Self> {
        Arc::new(Self {
            services: Mutex::new(services),
            scope: Mutex::new(None),
            proofs: Mutex::new(vec![]),
            methods: Mutex::new(vec![]),
        })
    }
    pub fn services(&self) -> Result<Arc<PiQueryServices>, UiError> {
        self.services
            .lock()
            .map_err(|_| stale())?
            .clone()
            .ok_or_else(stale)
    }
    pub fn prepare(
        &self,
        turn: RunId,
        revision: u64,
        choice: BuiltinScopeChoice,
        events: &[EntityId],
        replay: bool,
    ) -> Result<QuestionScope, UiError> {
        if revision == 0
            || revision > u32::MAX as u64
            || events.len() > 8
            || events.iter().collect::<BTreeSet<_>>().len() != events.len()
        {
            return Err(stale());
        }
        let service = self.services()?;
        let label = match &choice {
            BuiltinScopeChoice::Automatic => {
                if events.is_empty() {
                    "自动关联获准背景".into()
                } else {
                    "自动关联，含引用事件".into()
                }
            }
            BuiltinScopeChoice::General => "仅问题与通用背景".into(),
            BuiltinScopeChoice::Project { project } => format!(
                "项目：{}（含主动补充资料）",
                service
                    .projects
                    .project_label(*project)
                    .map_err(|_| stale())?
            ),
        };
        if !matches!(choice, BuiltinScopeChoice::Automatic) && !events.is_empty() {
            return Err(stale());
        }
        if (!events.is_empty() || matches!(choice, BuiltinScopeChoice::Project { .. }))
            && !crate::desktop_pi::memory_access(&service.profile, &service.llm)
        {
            return Err(error(
                "builtin_memory_scope_unavailable",
                "引用记录或项目需要当前模型获准使用记忆；也可移除引用后直接提问。",
            ));
        }
        let bound = events
            .iter()
            .map(|id| (service.events)(*id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(QuestionScope {
            turn,
            revision,
            choice,
            events: bound,
            label,
            read_only: true,
            replay,
            method_requested: false,
            method: None,
        })
    }
    pub fn install(&self, scope: QuestionScope) -> Result<(), UiError> {
        let mut current = self.scope.lock().map_err(|_| stale())?;
        if let Some(method) = &scope.method {
            let mut proofs = self.methods.lock().map_err(|_| stale())?;
            if proofs.len() >= 128 {
                return Err(stale());
            }
            proofs.push(MethodProof {
                turn: scope.turn,
                query_revision: scope.revision,
                revision: method.revision.clone(),
                epochs: method.epochs.clone(),
                references: method.evidence.clone(),
                option: (!method.ready).then(|| BuiltinMethodOption {
                    id: RunId::new(),
                    ..method.option.clone()
                }),
                entities: method.entities.clone(),
            });
        }
        *current = Some(scope);
        Ok(())
    }
    pub fn would_reset(&self, scope: &QuestionScope) -> Result<bool, UiError> {
        let current = self.scope.lock().map_err(|_| stale())?;
        Ok(scope.replay
            || current.as_ref().is_some_and(|old| {
                old.choice != scope.choice
                    || (!scope.events.is_empty()
                        && old
                            .events
                            .iter()
                            .map(|e| (e.id, e.version.as_str()))
                            .collect::<Vec<_>>()
                            != scope
                                .events
                                .iter()
                                .map(|e| (e.id, e.version.as_str()))
                                .collect::<Vec<_>>())
            }))
    }
    pub fn discard_replaced(&self, turn: RunId, revision: u64) -> Result<(), UiError> {
        self.proofs.lock().map_err(|_| stale())?.retain(|p| {
            p.query.lexical.query.query_id != turn
                || u64::from(p.query.lexical.query.revision) != revision
        });
        self.methods
            .lock()
            .map_err(|_| stale())?
            .retain(|p| (p.turn, p.query_revision) != (turn, revision));
        Ok(())
    }
    pub fn snapshot(&self) -> Option<QuestionScope> {
        self.scope.lock().ok()?.clone()
    }
    pub fn scope_is_current(&self, turn: RunId, revision: u64) -> bool {
        self.scope.lock().is_ok_and(|scope| {
            scope.as_ref().is_some_and(|current| {
                (current.turn, current.revision) == (turn, revision)
            })
        })
    }
    pub fn view(&self, can_adjust: bool) -> Option<BuiltinQueryScope> {
        self.snapshot().map(|s| BuiltinQueryScope {
            revision: s.revision,
            choice: s.choice,
            label: s.label,
            events: s
                .events
                .iter()
                .map(|e| BuiltinEventReference {
                    id: e.id,
                    label: e.label.clone(),
                })
                .collect(),
            read_only: s.read_only,
            can_adjust,
        })
    }
    pub fn set_intent(&self, turn: RunId, revision: u64, work: bool) -> Result<(), UiError> {
        let mut state = self.scope.lock().map_err(|_| stale())?;
        let s = state.as_mut().ok_or_else(stale)?;
        if s.turn != turn || s.revision != revision {
            return Err(stale());
        }
        s.read_only = s.replay || s.method_requested || !work
            || s.method.as_ref().is_some_and(|method| !method.ready);
        Ok(())
    }
    pub fn request_method(&self, turn: RunId, revision: u64) -> Result<(), UiError> {
        let mut state = self.scope.lock().map_err(|_| stale())?;
        let s = state.as_mut().ok_or_else(stale)?;
        if (s.turn, s.revision) != (turn, revision) || s.replay {
            return Err(stale());
        }
        s.read_only = true;
        s.method_requested = true;
        Ok(())
    }
    pub fn allows(&self, impact: ToolImpact) -> bool {
        self.scope.lock().is_ok_and(|s| {
            s.as_ref().is_some_and(|s| {
                !matches!(s.choice, BuiltinScopeChoice::General)
                    && (!s.read_only || impact == ToolImpact::Read)
                    && (s.method.is_none() || matches!(impact, ToolImpact::Read | ToolImpact::CreateFile))
            })
        })
    }
    pub fn background_allowed(&self) -> bool {
        self.scope.lock().is_ok_and(|s| {
            s.as_ref()
                .is_some_and(|s| !matches!(s.choice, BuiltinScopeChoice::General))
        })
    }
    pub fn processing_scope(&self, text: &str) -> Result<QuerySpec, UiError> {
        let scope = self.snapshot().ok_or_else(stale)?;
        if matches!(scope.choice, BuiltinScopeChoice::General) {
            return Err(stale());
        }
        let query = QuerySpec {
            schema_version: 1,
            query_id: scope.turn,
            revision: u32::try_from(scope.revision).map_err(|_| stale())?,
            text: text.into(),
            event_refs: vec![],
            project_hint: match scope.choice {
                BuiltinScopeChoice::Project { project } => Some(project),
                _ => None,
            },
            period: None,
            known_at: None,
            use_scope: UseScope::LongTerm,
        };
        query.validate().map_err(|_| stale())?;
        Ok(query)
    }
    pub fn current_project_sources(
        &self,
        text: &str,
    ) -> Result<(Option<Vec<SourceRef>>, bool), ToolError> {
        let query = self.processing_scope(text).map_err(|_| ToolError::Denied)?;
        if query.project_hint.is_none() {
            return Ok((None, false));
        }
        let (sources, truncated) = self
            .services()
            .map_err(|_| ToolError::Unavailable)?
            .related
            .sources_in_scope(&query, None)
            .map_err(|_| ToolError::Unavailable)?;
        Ok((Some(sources), truncated))
    }
    pub fn context_current(&self) -> bool {
        let Ok(service) = self.services() else {
            return false;
        };
        if let Some(scope) = self.snapshot() {
            if !scope
                .events
                .iter()
                .all(|old| (service.events)(old.id).is_ok_and(|now| now.version == old.version))
            {
                return false;
            }
            if let BuiltinScopeChoice::Project { project } = scope.choice
                && service.projects.project_label(project).is_err()
            {
                return false;
            }
        }
        let Ok(proofs) = self.proofs.lock() else {
            return false;
        };
        self.method_proofs_current(&service, true) && proofs.iter().all(|p| {
            service.hybrid.check_result(&p.query, &p.result).is_ok()
                && p.graph.current(&service, &p.query.lexical.processing_epochs, &crate::desktop_root::now())
                && p.result
                    .facts
                    .iter()
                    .flat_map(|g| g.primary.iter().chain(&g.conflicts))
                    .all(|f| {
                        service
                            .memory
                            .head_revision(f.claim.revision.entity_id, &UseScope::LongTerm)
                            .is_ok_and(|h| h == f.head_revision)
                    })
                && p.references.iter().all(|r| service.disclosable(r))
        })
    }
    /// Used only with a native, fully checked input seal and separate source /
    /// availability / egress guards. Opaque task tokens do not disclose bodies.
    pub fn commit_metadata_current(&self)->bool{
        let Ok(service)=self.services()else{return false};
        if let Some(scope)=self.snapshot(){
            if !scope.events.iter().all(|old|(service.events)(old.id).is_ok_and(|now|now.version==old.version)){return false}
            if let BuiltinScopeChoice::Project{project}=scope.choice&&service.projects.project_label(project).is_err(){return false}
        }
        let Ok(proofs)=self.proofs.lock()else{return false};
        self.method_proofs_current(&service, false) && proofs.iter().all(|p|{
            if !p.result.facts.is_empty()||!p.result.events.is_empty(){
                return service.hybrid.check_result(&p.query,&p.result).is_ok()
                    &&p.result.facts.iter().flat_map(|g|g.primary.iter().chain(&g.conflicts)).all(|f|service.memory.head_revision(f.claim.revision.entity_id,&UseScope::LongTerm).is_ok_and(|h|h==f.head_revision))
                    &&p.references.iter().all(|r|service.disclosable(r));
            }
            p.result.tasks.iter().all(|t|service.tasks.current_revision_token(t.task.task_id,&t.task.use_scope).is_ok_and(|r|r==t.task.revision))
                && p.graph.current(&service, &p.query.lexical.processing_epochs, &crate::desktop_root::now())
        })
    }
    pub fn clear(&self) {
        if let Ok(mut s) = self.scope.lock() {
            *s = None
        }
        if let Ok(mut p) = self.proofs.lock() {
            p.clear()
        }
        if let Ok(mut methods) = self.methods.lock() {
            methods.clear();
        }
    }
    fn method_proofs_current(&self, service: &PiQueryServices, check_sources: bool) -> bool {
        self.methods.lock().is_ok_and(|proofs| {
            proofs.iter().all(|p| {
                service.methods
                    .current_confirmed_revision(p.revision.entity_id, &UseScope::LongTerm, &p.epochs)
                    .is_ok_and(|current| current == p.revision)
                    && p.entities.iter().all(|revision| {
                        service.memory.entity(revision.entity_id).is_ok_and(|entry| entry.revision == *revision)
                    })
                    && (!check_sources || p.references.iter().all(|r| service.disclosable(r)))
            })
        })
    }
    /// Offers only confirmed knowledge in this work request's native scope.
    /// A work task's project is supplied by PiPreparation after task binding.
    pub fn method_catalog(
        &self,
        task_project: Option<EntityId>,
        live: &dyn Fn() -> bool,
    ) -> Result<Value, ToolError> {
        let service = self.services().map_err(|_| ToolError::Unavailable)?;
        let scope = self.snapshot().ok_or(ToolError::Denied)?;
        if !scope.permits_method_lookup() || !live()
            || !crate::desktop_pi::memory_access(&service.profile, &service.llm)
        {
            return Err(ToolError::Denied);
        }
        self.request_method(scope.turn, scope.revision).map_err(|_| ToolError::Stale)?;
        let project = match scope.choice {
            BuiltinScopeChoice::Automatic => task_project,
            BuiltinScopeChoice::Project { project } => Some(project),
            BuiltinScopeChoice::General => return Err(ToolError::Denied),
        };
        let epochs = service.profile.policy().cache_stamp().map_err(|_| ToolError::Stale)?.epochs;
        let search = service.methods.confirmed_in_project(project, &epochs)
            .map_err(|_| ToolError::Unavailable)?;
        let mut values = Vec::new();
        let mut disclosed = Vec::new();
        let mut bytes = 0;
        let mut incomplete = search.incomplete;
        for method in search.methods {
            if !method.references.iter().all(|r| service.disclosable(r)) {
                continue;
            }
            let p = method.procedure;
            let option = BuiltinMethodOption {
                id: RunId::new(),
                revision: p.revision.clone(),
                title: p.draft.title.clone(),
                purpose: p.draft.scope.purpose.clone(),
                project: p.draft.scope.project,
                audience: p.draft.scope.audience.clone(),
                parameters: p.draft.parameters.iter().map(|parameter| {
                    let value_type = serde_json::to_value(&parameter.value_type).ok()
                        .and_then(|value| value.as_str().map(str::to_string))
                        .unwrap_or_default();
                    BuiltinMethodParameter {
                        key: parameter.key.clone(), label: parameter.label.clone(),
                        value_type, required: parameter.required,
                    }
                }).collect(),
                prerequisites: p.draft.prerequisites.iter().map(|check| BuiltinMethodCondition {
                    key: check.key.clone(), label: check.description.clone(),
                }).collect(),
                exceptions: p.draft.exceptions.iter().enumerate().map(|(index, check)| BuiltinMethodCondition {
                    key: memoweave_procedures::exception_key(index), label: check.condition.clone(),
                }).collect(),
                components: p.draft.versions.iter().map(|constraint| constraint.component.clone()).collect(),
            };
            let description = json!({
                "revision": p.revision,
                "title": p.draft.title,
                "scope": p.draft.scope,
                "parameters": p.draft.parameters,
                "prerequisites": p.draft.prerequisites.iter().map(|c| &c.description).collect::<Vec<_>>(),
                "exceptions": p.draft.exceptions.iter().map(|e| &e.condition).collect::<Vec<_>>(),
            });
            bytes += description.to_string().len();
            if bytes > 24 * 1024 || values.len() >= 8 {
                incomplete = true;
                break;
            }
            values.push(description);
            disclosed.push(MethodProof {
                turn: scope.turn,
                query_revision: scope.revision,
                revision: p.revision,
                epochs: epochs.clone(),
                references: method.references,
                option: Some(option),
                entities: vec![],
            });
        }
        if !live() || self.snapshot().is_none_or(|s| (s.turn, s.revision) != (scope.turn, scope.revision)) {
            return Err(ToolError::Stale);
        }
        let mut proofs = self.methods.lock().map_err(|_| ToolError::Unavailable)?;
        disclosed.retain(|proof| {
            !proofs.iter().any(|p| {
                (p.turn, p.query_revision, &p.revision)
                    == (proof.turn, proof.query_revision, &proof.revision)
            })
        });
        if proofs.len() + disclosed.len() > 128 {
            return Err(ToolError::Unavailable);
        }
        proofs.extend(disclosed);
        Ok(json!({
            "methods": values,
            "incomplete": incomplete,
            "state": "identification_only",
            "guidance": "The user can select a method in the native current-input form and confirm its current values, preconditions and exceptions. If they asked to reuse a method, wait for that binding before applying its steps or saving a draft for it."
        }))
    }
    pub fn method_options(&self) -> Vec<BuiltinMethodOption> {
        let Some(scope) = self.snapshot() else { return vec![] };
        self.methods.lock().map(|proofs| {
            proofs.iter()
                .filter(|p| (p.turn, p.query_revision) == (scope.turn, scope.revision))
                .filter_map(|p| p.option.clone())
                .collect()
        }).unwrap_or_default()
    }
    pub fn bind_method(
        &self,
        next: &mut QuestionScope,
        documents: &crate::pi_documents::PiDocuments,
        input: &BuiltinMethodInput,
        epochs: &Epochs,
        generation: u64,
    ) -> Result<(), UiError> {
        use crate::pi_method_input::{prepare, stale as method_stale};
        let service = self.services()?;
        let prior = self.snapshot().ok_or_else(method_stale)?;
        let option = self.methods.lock().map_err(|_| method_stale())?.iter()
            .filter(|p| (p.turn, p.query_revision) == (prior.turn, prior.revision) && p.epochs == *epochs)
            .filter_map(|p| p.option.as_ref())
            .find(|option| option.id == input.option).cloned().ok_or_else(method_stale)?;
        let expected = &option.revision;
        let method = service.methods.confirmed(expected.entity_id, &UseScope::LongTerm, epochs)
            .map_err(|_| method_stale())?;
        if method.procedure.revision != *expected
            || !crate::desktop_pi::memory_access(&service.profile, &service.llm)
            || !method.references.iter().all(|r| service.disclosable(r))
        {
            return Err(method_stale());
        }
        let authority = memoweave_procedures::ReuseAuthority {
            now: crate::desktop_root::now(), epochs: epochs.clone(), foreground_generation: generation,
        };
        next.method = Some(Arc::new(prepare(&service, documents, method, option, input, authority)?));
        Ok(())
    }
    pub fn input_dependencies(&self)->Result<Value,ToolError>{
        use sha2::{Digest,Sha256};
        let proofs=self.proofs.lock().map_err(|_|ToolError::Unavailable)?;
        let mut values=proofs.iter().map(|p|{
            let raw=zeroize::Zeroizing::new(serde_json::to_vec(&p.result).map_err(|_|ToolError::Unavailable)?);
            Ok(json!({"query":p.query,"result_sha256":format!("{:x}",Sha256::digest(&*raw)),"literal_references":p.references}))
        }).collect::<Result<Vec<Value>,ToolError>>()?;
        let methods = self.methods.lock().map_err(|_| ToolError::Unavailable)?;
        values.extend(methods.iter().map(|p| json!({
            "method_revision": p.revision, "turn": p.turn, "query_revision": p.query_revision,
            "epochs": p.epochs, "literal_references": p.references, "entities": p.entities,
        })));
        drop(methods);
        drop(proofs);
        let current = self.snapshot();
        if let Some(method) = current.as_ref().and_then(|s| s.method.as_deref()) {
            let raw = zeroize::Zeroizing::new(serde_json::to_vec(&method.context).map_err(|_| ToolError::Unavailable)?);
            values.push(json!({"method_input_sha256": format!("{:x}", Sha256::digest(&*raw))}));
        }
        Ok(json!(values))
    }
    pub fn publication_references(&self)->Result<Vec<EvidenceRef>,ToolError>{
        let mut refs = self.proofs.lock().map_err(|_|ToolError::Unavailable)?.iter()
            .flat_map(|p| references(&p.result)).collect::<Vec<_>>();
        let methods = self.methods.lock().map_err(|_| ToolError::Unavailable)?;
        refs.extend(methods.iter().flat_map(|p| p.references.iter().cloned()));
        Ok(refs)
    }
    pub fn preparation_tasks(&self)->Result<Vec<memoweave_tasks::Task>,ToolError>{
        let scope=self.snapshot().ok_or(ToolError::Denied)?;
        if !scope.permits_preparation_lookup()||!self.context_current(){return Err(ToolError::Denied)}
        Ok(self.proofs.lock().map_err(|_|ToolError::Unavailable)?.iter().filter(|p|p.query.lexical.query.query_id==scope.turn&&u64::from(p.query.lexical.query.revision)==scope.revision).flat_map(|p|p.result.tasks.iter().map(|t|t.task.clone())).collect())
    }
    /// The model turn has ended. Retire a task projection changed by our exact
    /// native stage receipt, retaining its original literal-source dependencies.
    pub fn retire_prepared_projection(&self,id:EntityId){
        if let Ok(mut proofs)=self.proofs.lock(){for proof in &mut *proofs{proof.result.tasks.retain(|t|t.task.task_id!=id);}}
    }
    pub fn search(&self, text: &str, live: WorkGate) -> Result<RecallResult, ToolError> {
        self.search_with_facets(text, &[], live)
    }

    pub fn search_with_facets(&self, text: &str, facets: &[String], live: WorkGate) -> Result<RecallResult, ToolError> {
        let (mut result, primary) = self.search_pass(text, true, live.clone())?;
        let mut proofs = vec![primary];
        if !facets.is_empty() {
            let mut lists = vec![std::mem::take(&mut result.hits)];
            let mut paths = result.context["evidence_paths"].as_array().cloned().unwrap_or_default();
            let mut incomplete = result.context["incomplete"].as_bool().unwrap_or(false);
            for facet in facets {
                let (other, proof) = match self.search_pass(facet, false, live.clone()) {
                    Ok(pass) => pass,
                    Err(ToolError::Unavailable) if live() => {
                        result.gaps.push("focused_recall_unavailable".into());
                        incomplete = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                lists.push(other.hits);
                for path in other.context["evidence_paths"].as_array().into_iter().flatten() {
                    if !paths.contains(path) {
                        paths.push(path.clone());
                    }
                }
                incomplete |= other.context["incomplete"].as_bool().unwrap_or(false);
                result.gaps.extend(other.gaps);
                proofs.push(proof);
            }
            result.hits = interleave_hits(lists);
            while !paths.is_empty()
                && serde_json::to_vec(&paths).map_err(|_| ToolError::Unavailable)?.len() > 6 * 1024
            {
                paths.pop();
                incomplete = true;
            }
            result.context["evidence_paths"] = json!(paths);
            result.context["incomplete"] = json!(incomplete);
            result.gaps.sort_unstable();
            result.gaps.dedup();
        }
        let service = self.services().map_err(|_| ToolError::Unavailable)?;
        let now = crate::desktop_root::now();
        if !live() || proofs.iter().any(|proof| {
            service.hybrid.check_result(&proof.query, &proof.result).is_err()
                || !proof.graph.current(&service, &proof.query.lexical.processing_epochs, &now)
        }) || !result.hits.iter().all(|hit| service.disclosable(&hit.reference)) {
            return Err(ToolError::Stale);
        }
        let mut current = self.proofs.lock().map_err(|_| ToolError::Unavailable)?;
        if current.len() + proofs.len() > 128 {
            return Err(ToolError::Unavailable);
        }
        current.extend(proofs);
        Ok(result)
    }

    fn search_pass(&self, text: &str, primary: bool, live: WorkGate) -> Result<(RecallResult, Proof), ToolError> {
        let service = self.services().map_err(|_| ToolError::Unavailable)?;
        let scope = self.snapshot().ok_or(ToolError::Denied)?;
        if matches!(scope.choice, BuiltinScopeChoice::General) || !live() {
            return Err(ToolError::Denied);
        }
        let stamp = service
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| ToolError::Denied)?;
        let now = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let query = HybridQuery {
            operation_use_scope: None,
            input_use_scope: None,
            lexical: FulltextQuery {
                query: QuerySpec {
                    schema_version: 1,
                    query_id: scope.turn,
                    revision: u32::try_from(scope.revision).map_err(|_| ToolError::Invalid)?,
                    text: text.into(),
                    event_refs: vec![],
                    project_hint: match scope.choice {
                        BuiltinScopeChoice::Project { project } => Some(project),
                        _ => None,
                    },
                    period: None,
                    known_at: None,
                    use_scope: UseScope::LongTerm,
                },
                processing_epochs: stamp.epochs.clone(),
                limit: 32,
            },
            valid_at: now.clone(),
            known_at: now,
            task_ids: vec![],
            object_ids: vec![],
            work_events: scope
                .events
                .iter()
                .filter(|e| e.work_event)
                .map(|e| e.id)
                .collect(),
            relation_hops: 1,
            query_source: None,
            ephemeral_query: false,
        };
        let mut result = service
            .semantic
            .search_for_agent(&service.hybrid, &query, stamp, live.clone())
            .map_err(|_| ToolError::Unavailable)?;
        result
            .evidence
            .retain(|h| service.disclosable(&h.reference));
        result.facts.retain(|g| {
            g.primary.iter().chain(&g.conflicts).all(|f| {
                !f.claim.body.evidence.is_empty()
                    && f.claim.body.evidence.iter().all(|r| service.disclosable(r))
            })
        });
        result.tasks.retain(|t| {
            !t.task.sources.is_empty()
                && t.task
                    .sources
                    .iter()
                    .chain(&t.context_evidence)
                    .all(|r| service.disclosable(r))
        });
        result.events.retain(|e| {
            !e.event.evidence.is_empty()
                && e.event
                    .evidence
                    .iter()
                    .all(|r| service.disclosable(&r.reference))
        });
        let mut incomplete =
            result.facts.len() > 8 || result.tasks.len() > 8 || result.events.len() > 8;
        result.facts.truncate(8);
        result.tasks.truncate(8);
        result.events.truncate(8);
        while serde_json::to_vec(&(&result.facts, &result.tasks, &result.events))
            .map_err(|_| ToolError::Unavailable)?
            .len()
            > 24 * 1024
        {
            incomplete = true;
            if result.events.pop().is_none()
                && result.tasks.pop().is_none()
                && result.facts.pop().is_none()
            {
                return Err(ToolError::Unavailable);
            }
        }
        let project = query.lexical.query.project_hint.and_then(|project| service.memory.resolve_entity(project).ok())
            .map(|p| p.entity.id);
        if query.lexical.query.project_hint.is_some() && project.is_none() {
            return Err(ToolError::Stale);
        }
        let mut graph = crate::pi_recall_graph::expand(
            &service, &result, &query.work_events, project, &query.known_at, &query.lexical.processing_epochs, live.as_ref(),
        );
        let graph_refs: HashSet<_> = graph.paths.iter().flat_map(|path| path.references()).cloned().collect();
        let mut refs = references(&result);
        let tail = refs.split_off(refs.len().min(8));
        refs.extend(graph.paths.iter().flat_map(|path| path.references()).cloned());
        for hit in result.evidence.iter().take(6) {
            if !live() {
                return Err(ToolError::Denied);
            }
            refs.extend(crate::pi_recall_graph::adjacent_references(&service, &hit.reference));
        }
        refs.extend(tail);
        let quoted_sources: BTreeSet<_> = scope.events.iter()
            .flat_map(|e| e.sources.iter().map(|(s, _)| s.idempotency_key())).collect();
        let terms = text.to_lowercase().chars().collect::<BTreeSet<_>>();
        let mut raw_sources = scope
            .events
            .iter()
            .filter(|e| !e.work_event)
            .flat_map(|e| e.sources.iter().cloned())
            .map(|(s, name)| {
                let lower = name.to_lowercase();
                let score = terms.iter().filter(|c| lower.contains(**c)).count();
                (std::cmp::Reverse(score), s)
            })
            .collect::<Vec<_>>();
        raw_sources.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.idempotency_key().cmp(&b.1.idempotency_key()))
        });
        if raw_sources.len() > 32 {
            incomplete = true
        }
        raw_sources.truncate(32);
        let mut explicit_refs = vec![];
        for (_, source) in raw_sources {
            let Ok(record) = service.sources.current(&source, &UseScope::LongTerm) else {
                incomplete = true;
                continue;
            };
            let Ok(view) = service.sources.view(&source, &UseScope::LongTerm) else {
                incomplete = true;
                continue;
            };
            if let Some(unit) = view.units.iter().find(|u| !u.text.is_empty()) {
                let reference = EvidenceRef {
                    source: source.clone(),
                    source_revision: record.revision,
                    locator: memoweave_ingestion::EvidenceLocator::Text {
                        unit: unit.unit.clone(),
                        start_char: 0,
                        end_char: unit.text.chars().count().min(1200) as u32,
                    },
                };
                if service.disclosable(&reference) {
                    explicit_refs.push(reference);
                }
            }
        }
        let mut seen = HashSet::new();
        let mut hits = vec![];
        let mut groups = vec![];
        let mut source_days = vec![];
        let rest = refs.split_off(refs.len().min(8));
        let all_refs = refs.into_iter().chain(explicit_refs).chain(rest);
        for (rank, reference) in all_refs.enumerate() {
            if hits.len() >= 64 {
                incomplete = true;
                break;
            }
            if !live() {
                return Err(ToolError::Denied);
            }
            let reference = if rank < 32 && !graph_refs.contains(&reference) {
                crate::pi_recall_graph::context_reference(&service, &reference)
            } else { reference };
            if !seen.insert(reference.clone()) {
                continue;
            }
            let resolved = service
                .sources
                .resolve(&reference, &UseScope::LongTerm)
                .map_err(|_| ToolError::Denied)?;
            if resolved.current_revision != reference.source_revision {
                return Err(ToolError::Stale);
            }
            if let Some(text) = resolved.exact_text {
                groups.push(resolved.canonical_group);
                source_days.push(occurrence_day(&resolved.time.occurred));
                hits.push(FulltextHit {
                    document_key: format!("pi-context-{}", reference.source.idempotency_key()),
                    reference,
                    exact_text: text,
                    project: query.lexical.query.project_hint,
                    rank: 1. / (60. + rank as f64 + 1.),
                });
            }
        }
        let passages: Vec<_> = hits.iter().zip(&groups).map(|(hit, group)| memoweave_retrieval::recall_rank::Passage {
            text: &hit.exact_text, group, prior: hit.rank,
            explicit: quoted_sources.contains(&hit.reference.source.idempotency_key()),
        }).collect();
        let question_day = occurrence_day(&OccurrenceTime::Known { at: query.valid_at.clone() });
        let order = memoweave_retrieval::recall_rank::rank_temporal_passages(text, &passages, question_day, &source_days);
        incomplete |= order.len() > 32 || graph.truncated;
        let mut available: Vec<_> = hits.into_iter().map(Some).collect();
        let mut hits: Vec<_> = order.into_iter().filter_map(|i| available[i].take()).collect();
        crate::pi_recall_graph::prefer_distinct_quotes(&mut hits);
        crate::pi_recall_graph::prioritize_path_quotes(&mut hits, &graph);
        hits.truncate(32);
        crate::pi_recall_graph::retained_paths(&mut graph, &hits.iter().map(|hit| hit.reference.clone()).collect());
        incomplete |= graph.truncated;
        if !primary {
            result.facts.clear();
            result.tasks.clear();
            result.events.clear();
        }
        let mut context = json!({"facts":result.facts,"tasks":result.tasks,"events":result.events,"incomplete":incomplete,"evidence_paths":graph.paths,"note":"Follow the original quotes along each evidence path. Preserve state, dates, negation, versions, actor and contribution extent. A candidate or shared source can guide lookup; only the cited evidence can support the answer."});
        let temporal = memoweave_retrieval::temporal::TemporalQuery::new(text, question_day);
        if temporal.active() {
            context["temporal_query"] = json!(temporal);
        }
        while serde_json::to_vec(&context).map_err(|_| ToolError::Unavailable)?.len() > 30 * 1024
            && !graph.paths.is_empty()
        {
            graph.paths.pop();
            graph.truncated = true;
            context["evidence_paths"] = json!(graph.paths);
            context["incomplete"] = json!(true);
        }
        if serde_json::to_vec(&context)
            .map_err(|_| ToolError::Unavailable)?
            .len()
            > 32 * 1024
        {
            return Err(ToolError::Unavailable);
        }
        let gaps = result
            .gaps
            .iter()
            .map(|g| g.code.clone())
            .chain(graph.truncated.then(|| "evidence_path_budget_reached".into()))
            .chain(incomplete.then(|| "question_context_incomplete".into()))
            .collect();
        let proof = Proof {
            query,
            result,
            references: hits.iter().map(|h| h.reference.clone()).collect(),
            graph,
        };
        Ok((RecallResult {
            hits,
            context,
            gaps,
            quoted_sources,
        }, proof))
    }
}
fn interleave_hits(lists: Vec<Vec<FulltextHit>>) -> Vec<FulltextHit> {
    let order = memoweave_retrieval::recall_rank::interleave_facets(
        &lists.iter().map(|list| list.iter().map(|hit| &hit.reference).collect()).collect::<Vec<_>>(),
        6,
        32,
    );
    let mut hits: Vec<Vec<_>> = lists.into_iter().map(|list| list.into_iter().map(Some).collect()).collect();
    order.into_iter().filter_map(|(pass, index)| hits[pass][index].take()).collect()
}
impl PiQueryServices {
    pub(crate) fn disclosable(&self, reference: &EvidenceRef) -> bool {
        crate::desktop_pi::evidence_egress(&self.profile, &self.llm, &self.sources, reference)
    }
}
fn references(result: &HybridResult) -> Vec<EvidenceRef> {
    result
        .evidence
        .iter()
        .map(|h| h.reference.clone())
        .chain(
            result
                .facts
                .iter()
                .flat_map(|g| g.primary.iter().chain(&g.conflicts))
                .flat_map(|f| f.claim.body.evidence.iter().cloned()),
        )
        .chain(
            result
                .tasks
                .iter()
                .flat_map(|t| t.task.sources.iter().chain(&t.context_evidence).cloned()),
        )
        .chain(
            result
                .events
                .iter()
                .flat_map(|e| e.event.evidence.iter().map(|v| v.reference.clone())),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_memory_search_accepts_an_optional_evidence_scan_and_bounds_facets() {
        let old = MemorySearch::parse(&json!({"query":"北岸报价"})).unwrap();
        assert!(old.facets.is_empty());
        assert!(!old.scan_evidence);
        let request = MemorySearch::parse(&json!({"query":"北岸报价","facets":[" 北岸报价 ","西岸运费"],"scan_evidence":true})).unwrap();
        assert_eq!(request.facets, ["西岸运费"]);
        assert!(request.scan_evidence);
        for invalid in [
            json!({"query":"报价","facets":["a","b","c"]}),
            json!({"query":"报价","facets":[" "]}),
            json!({"query":"报价","project":"another-project"}),
            json!({"query":"报价","scan_evidence":32}),
            json!({"query":"报价","facets":["工".repeat(171)]}),
        ] {
            assert!(MemorySearch::parse(&invalid).is_err());
        }
    }
}
