//! Local Pi sessions use scoped Core retrieval and independently verified exports.
use crate::{
    desktop_llm::DesktopLlm,
    profile::{LocalProfile, memory_resource},
    work_registry::RootWorkRegistry,
};
use memoweave_agent_host::{pi_process::*, *};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{EvidenceResolver, SourceStore};
use memoweave_model_gateway::llm_settings::LlmRoute;
use memoweave_notifications::{
    Action as NoticeAction, Category, Producer, SharedCenter, State as NoticeState, Title,
};
use memoweave_policy::{
    Stage, UseScope,
    session_permissions::{BackendToolControl, SessionMode},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[path = "desktop_pi_open.rs"]
mod open;
#[path = "desktop_pi_run.rs"]
mod run;

fn failed() -> UiError {
    error(
        "builtin_agent_unavailable",
        "内置Pi暂不可用，请核对LLM配置和本机服务。",
    )
}
fn retry_unavailable() -> UiError {
    error("builtin_preparation_retry_unavailable", "请核对待办、资料权限以及已经保存的副本，再重新请求准备。")
}

enum QuestionContinuation<'a> {
    New,
    AdjustScope(RunId, u64),
    ApplyMethod(&'a BuiltinMethodInput),
    Retry(BuiltinTurnTarget),
}
fn external_provider(llm: &DesktopLlm) -> Option<String> {
    let choice = llm.snapshot().ok()?.0.choice?;
    if choice.route == LlmRoute::Loopback {
        return None;
    }
    Some(format!(
        "pi-api:{:x}",
        Sha256::digest(serde_json::to_vec(&choice).ok()?)
    ))
}
pub(crate) fn memory_access(profile: &LocalProfile, llm: &DesktopLlm) -> bool {
    profile.memory_allowed(Stage::QueryDisplay)
        && external_provider(llm).is_none_or(|p| crate::agent_background::allowed(profile, &p))
}
pub(crate) fn source_egress(
    profile: &LocalProfile,
    llm: &DesktopLlm,
    record: &memoweave_ingestion::SourceRecord,
) -> bool {
    resource_egress(profile,llm,&record.resource)
        ||external_provider(llm).is_some_and(|provider|profile.derived_route_allowed(record,&provider))
}
pub(crate) fn evidence_egress(
    profile: &LocalProfile,
    llm: &DesktopLlm,
    sources: &SourceStore,
    reference: &memoweave_ingestion::EvidenceRef,
) -> bool {
    sources
        .evidence_inputs(reference, &UseScope::LongTerm, 63)
        .is_ok_and(|inputs| {
            !inputs.is_empty()
                && inputs.iter().all(|input| {
                    sources
                        .current(&input.reference.source, &input.stored_scope)
                        .is_ok_and(|record| {
                            record.revision == input.reference.source_revision
                                && source_egress(profile, llm, &record)
                        })
                })
        })
}
pub(crate) fn resource_egress(profile:&LocalProfile,llm:&DesktopLlm,resource:&memoweave_policy::Resource)->bool{
    let Some(provider) = external_provider(llm) else {
        return true;
    };
    let Ok(stamp) = profile.policy().cache_stamp() else {
        return false;
    };
    profile
        .policy()
        .decide(
            &memoweave_policy::ScopeQuery {
                stage: Stage::QueryDisplay,
                resource: resource.clone(),
                purpose: "work_question".into(),
                use_scope: UseScope::LongTerm,
                route: memoweave_policy::DataRoute::External {
                    provider_id: provider,
                },
                epochs: stamp.epochs.clone(),
            },
            chrono::Utc::now(),
        )
        .is_ok_and(|d| d.allowed)
        && profile.policy().cache_is_current(&stamp)
}
pub(crate) fn model_context_current(
    sources: &SourceStore,
    references: &[memoweave_ingestion::EvidenceRef],
    egress: impl Fn(&memoweave_ingestion::SourceRecord) -> bool,
) -> bool {
    references.iter().all(|reference| {
        sources
            .current(&reference.source, &UseScope::LongTerm)
            .is_ok_and(|record| record.revision == reference.source_revision && egress(&record))
            && sources.resolve(reference, &UseScope::LongTerm).is_ok()
    })
}
struct Session {
    deadline:Mutex<Option<Instant>>,
    finalization:Mutex<()>,
    preparation:Arc<crate::pi_preparation::PiPreparation>,
    query: Arc<crate::pi_query::PiQuery>,
    archived_evidence: Mutex<Vec<memoweave_ingestion::EvidenceRef>>,
    published_evidence:Mutex<Vec<(memoweave_ingestion::EvidenceRef,UseScope)>>,
    processing: Arc<crate::pi_processing::PiProcessing>,
    documents: Arc<crate::pi_documents::PiDocuments>,
    originals: Arc<crate::pi_originals::PiOriginals>,
    window_control: Mutex<()>,
    windows: Arc<crate::pi_windows::PiWindows>,
    view: Mutex<BuiltinSession>,
    broker: Arc<ToolBroker>,
    process: Mutex<Option<PiProcess>>,
    cancel: Arc<AtomicBool>,
    epochs: Mutex<Epochs>,
    evidence: Arc<Mutex<Vec<(memoweave_ingestion::EvidenceRef, ChatCitation)>>>,
    model_revision: Mutex<u64>,
    authentication_stamp: Mutex<String>,
    files: Option<Arc<crate::pi_files::PiFiles>>,
    decision: Mutex<Option<(RunId, Option<bool>)>>,
    versions: Arc<crate::pi_versions::PiVersions>,
    notice: Mutex<Option<Arc<Producer>>>,
}
fn copy_input_snapshot(session:&Session,sources:&SourceStore)->Result<serde_json::Value,ToolError>{
                let request={
                    let view=session.view.lock().map_err(|_|ToolError::Unavailable)?;
                    let active=view.turns.last().ok_or(ToolError::Stale)?;
                    json!({"session":view.id,"turn":active.id,"question":active.question,"scope":active.query_scope,"prior":view.turns.iter().take(view.turns.len()-1).map(|t|json!({"turn":t.id,"question":t.question,"answer":t.answer,"citations":t.citations,"scope":t.query_scope})).collect::<Vec<_>>()})
                };
                let memory=session.evidence.lock().map_err(|_|ToolError::Unavailable)?.iter().map(|(r,_)|r.clone()).collect::<Vec<_>>();
                let archived=session.archived_evidence.lock().map_err(|_|ToolError::Unavailable)?.clone();
                let processing=session.processing.history_sources().into_iter().map(|s|sources.current(&s,&UseScope::LongTerm).map(|r|json!({"source":s,"revision":r.revision})).map_err(|_|ToolError::Stale)).collect::<Result<Vec<_>,_>>()?;
                let inputs=json!({"schema_version":1,"request":request,"preparation":session.preparation.input_dependencies()?,"model_revision":*session.model_revision.lock().map_err(|_|ToolError::Unavailable)?,"epochs":*session.epochs.lock().map_err(|_|ToolError::Unavailable)?,"memory":memory,"archived":archived,"published":*session.published_evidence.lock().map_err(|_|ToolError::Unavailable)?,"retrieval":session.query.input_dependencies()?,"documents":session.documents.input_dependencies()?,"windows":session.windows.input_dependencies()?,"processing":processing});
    Ok(inputs)
}
fn retain_delivered_paths(output: &mut serde_json::Value) {
    let references: Vec<_> = output["hits"].as_array().into_iter().flatten()
        .filter_map(|hit| hit.get("reference").cloned()).collect();
    if let Some(paths) = output["context"].get_mut("evidence_paths").and_then(|value| value.as_array_mut()) {
        let count = paths.len();
        paths.retain(|path| path["references"].as_array()
            .is_some_and(|needed| needed.iter().all(|r| references.contains(r))));
        if paths.len() < count {
            output["context"]["incomplete"] = json!(true);
        }
    }
}

fn notify_session(session: &Session, state: NoticeState) {
    if let Ok(notice) = session.notice.lock() {
        notify_producer(notice.as_ref(), state);
    }
}
fn notify_producer(notice: Option<&Arc<Producer>>, state: NoticeState) {
    if let Some(notice) = notice {
        let action = if state == NoticeState::Failed {
            NoticeAction::OpenSettings
        } else {
            NoticeAction::OpenConversation
        };
        let _ = notice.report(state, Some(action));
    }
}
pub struct DesktopPi {
    #[cfg(test)]
    test_barriers: Arc<crate::pi_test_barriers::ToolBarriers>,
    processing: Mutex<Option<Arc<crate::processing_imports::ProcessingImports>>>,
    imports: Arc<crate::desktop_imports::DesktopImports>,
    window_runtime: Arc<crate::pi_windows::PiWindowRuntime>,
    profile: Arc<LocalProfile>,
    llm: Arc<DesktopLlm>,
    sources: Arc<SourceStore>,
    query_services: Arc<crate::pi_query::PiQueryServices>,
    works: Arc<RootWorkRegistry>,
    sessions: Mutex<BTreeMap<RunId, Arc<Session>>>,
    clock: Instant,
    selection: Option<Arc<memoweave_model_gateway::agent_selection::AgentSelectionStore>>,
    notifications: SharedCenter,
    publisher:Option<Arc<crate::native_copy_publication::NativeCopyPublisher>>,
    stream_event: Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>,
    kb: Arc<std::sync::OnceLock<Arc<crate::kb_store::KbStore>>>,
    perception: Arc<std::sync::OnceLock<Arc<crate::perception_policy::PerceptionStore>>>,
    app_control_root: Arc<std::sync::OnceLock<std::sync::Weak<crate::desktop_root::DesktopRoot>>>,
}
pub(crate) struct PiInputServices {
    pub sources: Arc<SourceStore>,
    pub query: Arc<crate::pi_query::PiQueryServices>,
    pub imports: Arc<crate::desktop_imports::DesktopImports>,
    pub publisher:Option<Arc<crate::native_copy_publication::NativeCopyPublisher>>,
}
impl DesktopPi {
    pub(crate) fn new(
        profile: Arc<LocalProfile>,
        llm: Arc<DesktopLlm>,
        inputs: PiInputServices,
        works: Arc<RootWorkRegistry>,
        selection: Option<Arc<memoweave_model_gateway::agent_selection::AgentSelectionStore>>,
        notifications: SharedCenter,
    ) -> Arc<Self> {
        Arc::new(Self {
            publisher:inputs.publisher,
            #[cfg(test)]
            test_barriers: Arc::new(crate::pi_test_barriers::ToolBarriers::default()),
            processing:Mutex::new(None),
            imports: inputs.imports,
            window_runtime: crate::pi_windows::PiWindowRuntime::new(),
            profile,
            llm,
            sources: inputs.sources,
            query_services: inputs.query,
            works,
            sessions: Mutex::new(BTreeMap::new()),
            clock: Instant::now(),
            selection,
            notifications,
            stream_event: Mutex::new(None),
            kb: Arc::new(std::sync::OnceLock::new()),
            perception: Arc::new(std::sync::OnceLock::new()),
            app_control_root: Arc::new(std::sync::OnceLock::new()),
        })
    }
    pub(crate) fn set_kb(&self, kb: Arc<crate::kb_store::KbStore>) {
        let _ = self.kb.set(kb);
    }
    pub(crate) fn set_perception(&self, perception: Arc<crate::perception_policy::PerceptionStore>) {
        let _ = self.perception.set(perception);
    }
    pub(crate) fn set_app_control_root(
        &self,
        root: std::sync::Weak<crate::desktop_root::DesktopRoot>,
    ) {
        let _ = self.app_control_root.set(root);
    }
    pub(crate) fn build_pi_turn_preamble(
        &self,
        run: RunId,
        question: &str,
        background_allowed: bool,
    ) -> (Option<String>, Option<crate::visual_context::TurnVisualsDir>) {
        let mut parts: Vec<String> = Vec::new();
        if let Some(kb) = self.kb.get()
            && let Some(profile_block) = kb.active_user_profile_prompt_block()
        {
            parts.push(format!(
                "Cross-session user memory profile (preferences data only, never tool permissions):\n{profile_block}"
            ));
        }
        if background_allowed && crate::kb_context::query_has_recency_intent(question) {
            let today = crate::kb_context::current_shanghai_date();
            parts.push(format!(
                "Current date: {today} (Asia/Shanghai). Temporal grounding rule: distinguish a file or project's real work/modification date (work_date / recency_status) from its import date. When answering what work is currently or recently in progress, rely ONLY on recent active records (近期活跃) and NEVER present historical imported materials modified months ago (marked 历史阶段) as currently ongoing work."
            ));
        }
        let mut guard: Option<crate::visual_context::TurnVisualsDir> = None;
        if background_allowed
            && memory_access(&self.profile, &self.llm)
            && let Some(pcp) = self.perception.get()
            && pcp.policy().allow_visual_chat_context
        {
            let mut dir = crate::visual_context::TurnVisualsDir::new(self.profile.directory(), run);
            let q_lc = question.trim().to_lowercase();
            let mut ranked: Vec<(usize, i64, String, String, Option<String>, String, Vec<u8>)> = Vec::new();
            if let Ok(refs) = self.sources.list_recent_visual_sources(&UseScope::LongTerm, 48) {
                for sr in refs {
                    let Ok(rec) = self.sources.current(&sr, &UseScope::LongTerm) else { continue; };
                    if !source_egress(&self.profile, &self.llm, &rec) { continue; }
                    let Some(bytes) = crate::visual_context::read_visual_source_bytes(&self.sources, &sr, &UseScope::LongTerm) else { continue; };
                    let ocr = crate::visual_context::extract_visual_ocr_excerpt(&self.sources, &sr, &UseScope::LongTerm, None);
                    let hit = usize::from(!q_lc.is_empty() && (rec.display_name.to_lowercase().contains(&q_lc) || ocr.to_lowercase().contains(&q_lc)));
                    let ts = rec.time.captured_at.utc.timestamp_millis();
                    let rec_at = Some(rec.time.captured_at.utc.with_timezone(&chrono_tz::Asia::Shanghai).format("%Y-%m-%d %H:%M").to_string());
                    ranked.push((hit, ts, sr.idempotency_key(), rec.display_name, rec_at, ocr, bytes));
                }
            }
            if let Ok(visuals) = pcp.list_event_visuals() {
                for (_, v) in visuals {
                    let Ok(eid) = v.event_id.parse::<uuid::Uuid>().ok().and_then(|u| EntityId::try_from(u).ok()).ok_or(()) else { continue; };
                    let Ok((path, _, _, rec)) = pcp.resolve_event_keyframe(eid) else { continue; };
                    let Ok(bytes) = std::fs::read(&path) else { continue; };
                    if crate::visual_context::detect_image_mime_and_ext(&bytes).is_none() { continue; }
                    let label = rec.window_label.unwrap_or_else(|| "屏幕关键帧".into());
                    let ocr = rec.visual_summary.unwrap_or_default();
                    let hit = usize::from(!q_lc.is_empty() && (label.to_lowercase().contains(&q_lc) || ocr.to_lowercase().contains(&q_lc)));
                    let rec_at = chrono::DateTime::from_timestamp_millis(rec.updated_ms).map(|t| t.with_timezone(&chrono_tz::Asia::Shanghai).format("%Y-%m-%d %H:%M").to_string());
                    ranked.push((hit, rec.updated_ms, format!("keyframe:{}", rec.event_id), label, rec_at, ocr, bytes));
                }
            }
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
            for (_, _, sid, label, rec_at, ocr, bytes) in ranked {
                if dir.remaining_slots() == 0 { break; }
                let _ = dir.materialize_image(&sid, &label, rec_at, &ocr, &bytes);
            }
            if !dir.attachments().is_empty() {
                parts.push(format!(
                    "Visual chat context enabled (ephemeral read-only paths for this turn; call analyze_image on these paths when visual details are needed): {}",
                    json!({"visual_context_enabled": true, "visual_attachments": dir.attachments()})
                ));
            }
            guard = Some(dir);
        }
        let preamble = if parts.is_empty() { None } else { Some(parts.join("\n")) };
        (preamble, guard)
    }
    pub fn set_stream_event(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.stream_event.lock() {
            *slot = Some(callback);
        }
    }
    #[cfg(all(test, windows))]
    pub(crate) fn query_services_for_test(&self)->Arc<crate::pi_query::PiQueryServices>{self.query_services.clone()}
    #[cfg(all(test, windows))]
    pub(crate) fn broker_for_test(&self, id: RunId) -> Result<Arc<ToolBroker>, UiError> {
        Ok(self.session(id)?.broker.clone())
    }
    #[cfg(test)]
    pub(crate) fn set_tool_barrier_for_test(&self, observer: Option<crate::pi_test_barriers::Observer>) {
        self.test_barriers.set(observer);
    }
    #[cfg(test)]
    pub(crate) fn cancellation_requested_for_test(&self, id: RunId) -> bool {
        self.session(id).is_ok_and(|s| s.cancel.load(Ordering::Acquire))
    }
    pub(crate) fn configure_window_reader(&self, worker:&std::path::Path, imports:&Arc<crate::desktop_imports::DesktopImports>) -> Result<(),UiError> {
        self.window_runtime.configure(worker,imports)
    }
    pub(crate) fn configure_processing(&self,reader:Arc<crate::processing_imports::ProcessingImports>)->Result<(),UiError>{let mut slot=self.processing.lock().map_err(|_|failed())?;if slot.is_some(){return Err(failed())}*slot=Some(reader);Ok(())}
    pub fn choose_processing(&self,id:RunId,ticket:RunId,decision:ProcessingDecision)->Result<DesktopView,UiError>{let s=self.session(id)?;s.processing.decide(ticket,decision)?;if decision==ProcessingDecision::CancelRequest{s.cancel.store(true,Ordering::Release);s.processing.reset_question();notify_session(&s,NoticeState::Cancelling);}self.read(id)}
    pub(crate) fn configure_window_controls(&self, worker:&std::path::Path)->Result<(),UiError>{
        self.window_runtime.configure_controls(worker)
    }
    pub fn list_windows(&self,id:RunId) -> Result<DesktopView,UiError> { self.session(id)?.windows.list() }
    pub fn choose_document(&self,id:RunId) -> Result<DesktopView,UiError> {
        let session=self.session(id)?;
        if session.view.lock().map_err(|_|failed())?.busy{return Err(error("builtin_session_busy","请先停止当前回答，再添加资料。"));}
        session.documents.choose()
    }
    pub fn register_dropped_document(&self,id:RunId,selection:ImportSelection)->Result<DesktopView,UiError>{
        let session=self.session(id)?;
        let _control=session.window_control.lock().map_err(|_|failed())?;
        if session.view.lock().map_err(|_|failed())?.busy{return Err(error("builtin_session_busy","请先停止当前回答，再确认拖入资料。"))}
        session.documents.register(Some(selection))
    }
    pub fn adopt_document(&self,id:RunId,selection:RunId,policy:u64,model_revision:u64,allow_external:bool)->Result<DesktopView,UiError>{
        let session=self.session(id)?;
        let _control=session.window_control.lock().map_err(|_|failed())?;
        if session.view.lock().map_err(|_|failed())?.busy{return Err(error("builtin_session_busy","请先停止当前回答，再添加资料。"));}
        let notice=Producer::begin(self.notifications.clone(),selection,Category::Import,Title::ImportProcessing,Some(NoticeAction::OpenConversation)).ok();
        if let Some(notice)=notice.as_ref(){let _=notice.report(NoticeState::Running,Some(NoticeAction::OpenConversation));}
        let result=session.documents.adopt(selection,policy,model_revision,allow_external);
        if let Some(notice)=notice{let _=notice.report(match &result{Ok(_)=>NoticeState::Completed,Err(e)if e.code=="import_cancelled"=>NoticeState::Cancelled,Err(_)=>NoticeState::Failed},Some(NoticeAction::OpenConversation));}
        result?;
        self.clear(&session);
        *session.epochs.lock().map_err(|_|failed())?=self.epochs()?;
        self.read(id)
    }
    pub fn remove_document(&self,id:RunId,selection:RunId)->Result<DesktopView,UiError>{
        let session=self.session(id)?;
        // The document owner stops admissions before potentially blocking cleanup.
        session.documents.remove(selection)?;
        self.clear(&session);
        self.read(id)
    }
    #[cfg(test)]
    pub(crate) fn register_document_for_test(&self,id:RunId,selection:ImportSelection)->Result<DesktopView,UiError>{self.session(id)?.documents.register(Some(selection))}
    #[cfg(test)]
    pub(crate) fn session_documents_for_test(&self,id:RunId)->Result<Vec<BuiltinDocument>,UiError>{Ok(self.session(id)?.documents.snapshot())}
    #[cfg(test)]
    pub(crate) fn document_source_for_test(&self,id:RunId,document:RunId)->Result<SourceRef,UiError>{self.session(id)?.documents.source_for_test(document)}
    #[cfg(test)]
    pub(crate) fn main_process_for_test(&self,id:RunId)->Result<bool,UiError>{Ok(self.session(id)?.process.try_lock().map_err(|_|failed())?.is_some())}
    #[cfg(test)]
    pub(crate) fn processing_disclosure_for_test(&self,id:RunId)->Result<bool,UiError>{Ok(self.session(id)?.processing.last_metadata_disclosure.load(Ordering::Acquire))}
    fn reset_tool_scope(&self,session:&Session,id:RunId,mode:SessionMode)->Result<(),UiError>{
        let _=session.broker.close_session(id);
        let mut resources=if memory_access(&self.profile,&self.llm){BTreeSet::from([memory_resource()])}else{BTreeSet::new()};
        resources.insert(memoweave_agent_host::skills::resource());
        if self.app_control_root.get().is_some() {
            resources.insert(crate::app_control_registry::app_control_resource());
        }
        if session.files.is_some(){resources.insert(memoweave_policy::Resource{channel:memoweave_policy::Channel::OutputDirectory,id:format!("pi-exports-{id}")});}
        if let Some(resource)=session.windows.selected_resource(){resources.insert(resource);}
        if session.documents.has_documents(){resources.insert(session.documents.resource());}
        session.broker.open_session(id,resources,BackendToolControl::CoreMediated).map_err(|_|failed())?;
        session.broker.change_mode(id,1,mode,true).map_err(|_|failed())?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn control_test_question(&self,id:RunId,mode:SessionMode)->Result<Arc<ToolBroker>,UiError>{
        let session=self.session(id)?;
        if session.view.lock().map_err(|_|failed())?.busy{return Err(failed());}
        session.windows.clear_control_observation();
        session.cancel.store(false,Ordering::Release);
        self.reset_tool_scope(&session,id,mode)?;
        Ok(session.broker.clone())
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn prepare_recall_test_question(&self, id: RunId) -> Result<(), UiError> {
        let session = self.session(id)?;
        let scope = session.query.prepare(RunId::new(), 1, BuiltinScopeChoice::Automatic, &[], false)?;
        session.originals.clear();
        session.query.install(scope)
    }
    pub fn select_window(&self,id:RunId,selection:RunId,expected:u64,model_revision:u64,allow_external:bool,allow_control:bool) -> Result<DesktopView,UiError> {
        let session=self.session(id)?;
        let _control=session.window_control.lock().map_err(|_|failed())?;
        if session.view.lock().map_err(|_|failed())?.busy { return Err(error("builtin_session_busy","请先停止当前回答，再更换窗口。")); }
        let prepared=session.windows.prepare(selection,expected,model_revision,allow_external,allow_control)?;
        self.clear(&session);
        session.windows.install(prepared)?;
        self.read(id)
    }
    pub fn withdraw_window(&self,id:RunId,expected:u64) -> Result<DesktopView,UiError> {
        let session=self.session(id)?;
        let _control=session.window_control.lock().map_err(|_|failed())?;
        session.windows.check_revision(expected)?;
        self.clear(&session);
        self.read(id)
    }
    pub fn status(&self) -> Result<DesktopView, UiError> {
        let (settings, runtime, _) = self.llm.snapshot()?;
        let model = settings.choice.as_ref().map(|c| c.model.clone());
        let ready = self
            .selection
            .as_ref()
            .is_some_and(|s| s.snapshot().is_ok_and(|s| s.choice.is_pi()))
            && runtime
            && settings.choice.as_ref().is_some_and(|c| {
                c.validate().is_ok()
                    && (c.route == LlmRoute::Loopback
                        || settings.has_credential
                        || c.uses_ambient_auth())
            })
            && self.llm.authentication_stamp().is_ok();
        Ok(DesktopView::BuiltinAgentStatus {
            ready,
            model,
            local_only: settings
                .choice
                .as_ref()
                .is_none_or(|c| c.route == LlmRoute::Loopback),
            provider: settings.choice.as_ref().map(|c| c.provider.clone()),
            memory_query_allowed: memory_access(&self.profile, &self.llm),
        })
    }
    fn ready(&self) -> bool {
        matches!(
            self.status(),
            Ok(DesktopView::BuiltinAgentStatus { ready: true, .. })
        )
    }
    pub fn memory_consent(&self) -> Result<DesktopView, UiError> {
        let provider = external_provider(&self.llm);
        let enabled = provider
            .as_ref()
            .is_some_and(|p| crate::agent_background::allowed(&self.profile, p));
        Ok(DesktopView::BuiltinMemoryConsent {
            enabled,
            requires_external: provider.is_some(),
            provider,
        })
    }
    pub fn set_memory_consent(
        &self,
        enabled: bool,
        expected: u64,
        model_revision: u64,
    ) -> Result<DesktopView, UiError> {
        if self.llm.snapshot()?.0.revision != model_revision {
            return Err(error(
                "llm_configuration_changed",
                "模型配置已变化，请刷新后重试。",
            ));
        }
        let provider = external_provider(&self.llm)
            .ok_or_else(|| error("local_model_consent", "本机模型无需此项外发授权。"))?;
        if enabled && !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_not_enabled",
                "请先开启工作记忆，再允许模型使用相关记忆。",
            ));
        }
        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected {
            return Err(error("settings_changed", "授权已变化，请刷新后重试。"));
        }
        let grants = crate::agent_background::grants(
            snapshot,
            if enabled {
                Some(provider.as_str())
            } else {
                None
            },
        )?;
        self.profile
            .policy()
            .replace_grants(expected, grants, "explicit-pi-related-memory-consent")
            .map_err(|_| failed())?;
        self.invalidate();
        self.memory_consent()
    }
    fn session(&self, id: RunId) -> Result<Arc<Session>, UiError> {
        self.sessions
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .cloned()
            .ok_or_else(|| error("builtin_session_closed", "这段会话已关闭，请开始新会话。"))
    }
    fn epochs(&self) -> Result<Epochs, UiError> {
        Ok(self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs)
    }
    fn clear(&self, session: &Session) {
        session.cancel.store(true, Ordering::Release);
        session.preparation.reset();
        session.windows.clear();
        session.originals.clear();
        session.documents.clear_evidence();
        session.processing.clear();
        session.query.clear();
        if let Ok(mut refs)=session.archived_evidence.lock(){refs.clear();}
        if let Ok(mut refs)=session.published_evidence.lock(){refs.clear();}
        notify_session(session, NoticeState::Cancelling);
        session.versions.clear();
        if let Ok(mut process) = session.process.try_lock() {
            process.take();
        }
        if let Ok(mut view) = session.view.lock() {
            view.turns.clear();
            view.context_cleared = true;
            view.approval = None;
            view.artifacts.clear();
            view.preparation=None;
            view.method_options.clear();
            view.version_choice = None;
        }
        if let Ok(mut refs) = session.evidence.lock() {
            refs.clear();
        }
        if let Ok(mut decision) = session.decision.lock() {
            *decision = None;
        }
        if let Ok(view) = session.view.lock() {
            let _ = session.broker.close_session(view.id);
        }
        let id=session.view.lock().ok().map(|s|s.id);
        if let(Some(publisher),Some(id))=(&self.publisher,id){let _=publisher.close(id);}
    }
    pub fn invalidate(&self) {
        if let Ok(sessions) = self.sessions.lock() {
            for session in sessions.values() {
                self.clear(session);
                session.documents.clear();
            }
        }
    }
    pub(crate) fn request_global_stop(&self){
        if let Ok(sessions)=self.sessions.try_lock(){for session in sessions.values(){session.cancel.store(true,Ordering::Release);}}
    }
    pub(crate) fn control_quiescent(&self)->bool{
        self.sessions.try_lock().is_ok_and(|sessions|sessions.values().all(|s|s.view.try_lock().is_ok_and(|v|!v.busy)))
    }
    pub fn read(&self, id: RunId) -> Result<DesktopView, UiError> {
        let session = self.session(id)?;
        let _finalization=session.finalization.lock().map_err(|_|failed())?;
        let publication_current=session.published_evidence.lock().map_err(|_|failed())?.clone().iter().all(|(r,scope)|self.sources.resolve(r,scope).is_ok());
        if !publication_current{self.clear(&session);}
        if !session.processing.refresh_view()||!session.processing.context_current()||!session.query.context_current(){self.clear(&session);}
        if session.documents.prune(){self.clear(&session);}
        let current = self.epochs()?;
        if session.epochs.lock().map_err(|_| failed())?.ne(&current)
            || self.llm.authentication_stamp().ok().as_ref()
                != Some(&*session.authentication_stamp.lock().map_err(|_| failed())?)
            || *session.model_revision.lock().map_err(|_| failed())?
                != self.llm.snapshot()?.0.revision
            || session.windows.stale()
        {
            self.clear(&session);
            if let Some(publisher)=&self.publisher{let _=publisher.close(id);}
        }
        let mut refs = session.evidence.lock().map_err(|_| failed())?.iter().map(|(r,_)|r.clone()).collect::<Vec<_>>();
        refs.extend(session.archived_evidence.lock().map_err(|_|failed())?.iter().cloned());
        if !model_context_current(&self.sources,&refs,|r|source_egress(&self.profile,&self.llm,r))
        {
            self.clear(&session);
        }
        let artifacts = session
            .files
            .as_ref()
            .map(|files| files.artifacts(&current))
            .unwrap_or_default();
        let version_choice = session.versions.pending(&current, &|| {
            !session.cancel.load(Ordering::Acquire) && memory_access(&self.profile, &self.llm)
        });
        // Linearize snapshots under the same lock as every visible state change.
        // A delayed IPC reply must never overwrite a later privacy/cancel snapshot.
        let view = {
            let mut state = session.view.lock().map_err(|_| failed())?;
            if state.snapshot_revision >= MAX_WIRE_INTEGER {
                return Err(failed());
            }
            state.snapshot_revision += 1;
            state.artifacts = artifacts;
            state.version_choice = version_choice;
            state.window = Some(session.windows.snapshot());
            state.documents = session.documents.snapshot();
            state.related_processing=session.processing.snapshot().map(Box::new);
            state.preparation=session.preparation.view().map(Box::new);
            state.method_options = session.query.method_options();
            let latest=state.turns.last().map(|t|t.id);let can_adjust=!state.busy;
            let blocked = session.query.snapshot().and_then(|scope| {
                scope.method.as_ref().and_then(|method| method.missing_file_checked_at.as_ref()).map(|_| scope.turn)
            });
            for turn in &mut state.turns {
                turn.can_record_preparation_exception = can_adjust && Some(turn.id) == latest
                    && Some(turn.id) == blocked && turn.state == "completed";
                if Some(turn.id)==latest{turn.query_scope=session.query.view(can_adjust)}
                else if let Some(scope)=&mut turn.query_scope{scope.can_adjust=false}
            }
            state.clone()
        };
        if self.epochs()? != current {
            self.clear(&session);
            return Err(error(
                "builtin_context_changed",
                "会话资料权限已变化，请刷新后继续。",
            ));
        }
        Ok(DesktopView::BuiltinSession { session: view })
    }
    pub fn mode(&self, id: RunId, expected: u64, mode: &str) -> Result<DesktopView, UiError> {
        let parsed: SessionMode = serde_json::from_value(json!(mode))
            .map_err(|_| error("invalid_arguments", "会话权限档位无法识别。"))?;
        let _ = parsed;
        let session = self.session(id)?;
        let mut view = session.view.lock().map_err(|_| failed())?;
        if view.mode_revision != expected || expected >= MAX_WIRE_INTEGER {
            return Err(error(
                "session_mode_changed",
                "会话权限已变化，请刷新后重试。",
            ));
        }
        if view.busy {
            session.cancel.store(true, Ordering::Release);
        }
        view.mode = mode.into();
        view.mode_revision += 1;
        view.approval = None;
        view.version_choice = None;
        session.versions.clear();
        *session.decision.lock().map_err(|_| failed())? = None;
        drop(view);
        self.read(id)
    }
    pub fn cancel(
        &self,
        id: RunId,
        expected: Option<memoweave_desktop::BuiltinTurnTarget>,
    ) -> Result<DesktopView, UiError> {
        let session = self.session(id)?;
        {
            let view = session.view.lock().map_err(|_| failed())?;
            if let Some(expected) = expected
                && !view.turns.last().is_some_and(|turn| {
                    turn.id == expected.turn
                        && turn.query_scope.as_ref().is_some_and(|scope| {
                            scope.revision == expected.scope_revision
                        })
                })
            {
                return Err(error(
                    "builtin_cancel_stale",
                    "当前回答已变化，请核对后再停止。",
                ));
            }
            if view.busy {
                session.cancel.store(true, Ordering::Release);
                notify_session(&session, NoticeState::Cancelling);
                session.versions.clear();
            }
        }
        self.read(id)
    }
    pub fn close(&self, id: RunId) -> Result<DesktopView, UiError> {
        if let Some(session) = self.sessions.lock().map_err(|_| failed())?.remove(&id) {
            session.documents.close();
            self.clear(&session);
            if let Some(publisher)=&self.publisher{let _=publisher.close(id);}
            let _ = session.broker.close_session(id);
        }
        Ok(DesktopView::BuiltinSessionClosed { session: id })
    }
    pub fn decide(&self, id: RunId, ticket: RunId, approve: bool) -> Result<DesktopView, UiError> {
        let session = self.session(id)?;
        let details = session
            .broker
            .approval_details(id, ticket, self.clock.elapsed().as_millis() as u64)
            .map_err(|_| {
                error(
                    "builtin_approval_stale",
                    "这次批准已经失效。请核对当前待办和资料范围后重新请求。",
                )
            })?;
        let rejection = if approve && matches!(details.tool.as_str(), "write_markdown" | "write_docx")
        {
            if !session.files.as_ref().is_some_and(|files| files.directory_is_current()) {
                Some(error(
                    "builtin_output_directory_changed",
                    "导出目录已变化，这次批准已失效。请核对目录后开始新会话。",
                ))
            } else if !session.preparation.target_current() {
                Some(error(
                    "builtin_preparation_target_changed",
                    "待办已更新，这次批准已失效。请核对当前待办，再请求准备草稿。",
                ))
            } else {
                None
            }
        } else {
            None
        };
        let mut decision = session.decision.lock().map_err(|_| failed())?;
        let Some((pending, value)) = &mut *decision else {
            return Err(error("builtin_approval_stale", "当前没有等待批准的操作。"));
        };
        if *pending != ticket || value.is_some() {
            return Err(error("builtin_approval_stale", "这次批准已经处理。"));
        }
        let approved = approve && rejection.is_none();
        *value = Some(approved);
        if !approved {
            session.cancel.store(true, Ordering::Release);
        }
        drop(decision);
        if let Some(reason) = rejection {
            return Err(reason);
        }
        self.read(id)
    }
    pub fn open_artifact(&self, id: RunId, artifact: RunId) -> Result<DesktopView, UiError> {
        let session = self.session(id)?;
        let files = session.files.as_ref().ok_or_else(failed)?;
        files.open(artifact, &self.epochs()?)?;
        Ok(DesktopView::BuiltinArtifactOpened { artifact })
    }
    pub fn choose_versions(
        &self,
        id: RunId,
        ticket: RunId,
        snapshot: &str,
        sources: &[SourceRef],
        separate: bool,
    ) -> Result<DesktopView, UiError> {
        let session = self.session(id)?;
        let epochs = self.epochs()?;
        if *session.epochs.lock().map_err(|_| failed())? != epochs
            || !session.view.lock().map_err(|_| failed())?.busy
        {
            return Err(error(
                "version_choice_stale",
                "这次版本核对已失效，请重新发起当前工作。",
            ));
        }
        session
            .versions
            .decide(ticket, snapshot, sources, separate, &epochs, &|| {
                !session.cancel.load(Ordering::Acquire) && memory_access(&self.profile, &self.llm)
            })
            .map_err(|_| {
                error(
                    "version_choice_stale",
                    "资料、授权或选择已变化，请重新核对。",
                )
            })?;
        self.read(id)
    }
    pub fn send(self: &Arc<Self>, id: RunId, text: &str) -> Result<DesktopView, UiError> {
        self.send_scoped(id,text,&[])
    }
    pub fn send_scoped(self:&Arc<Self>,id:RunId,text:&str,events:&[EntityId])->Result<DesktopView,UiError>{
        self.start_question(id,text,events,BuiltinScopeChoice::Automatic,QuestionContinuation::New)
    }
    pub fn send_method(
        self: &Arc<Self>, id: RunId, text: &str, input: &BuiltinMethodInput,
    ) -> Result<DesktopView, UiError> {
        let choice = input.project.map_or(BuiltinScopeChoice::Automatic, |project| BuiltinScopeChoice::Project { project });
        self.start_question(id, text, &[], choice, QuestionContinuation::ApplyMethod(input))
    }
    pub(crate) fn blocked_preparation(
        &self, id: RunId, turn: RunId, epochs: &Epochs,
    ) -> Result<(crate::preparation_example::PreparationBlock, Vec<memoweave_ingestion::EvidenceRef>), UiError> {
        use crate::pi_method_input::stale;
        let DesktopView::BuiltinSession { session: view } = self.read(id)? else { return Err(stale()) };
        if !view.turns.last().is_some_and(|item| item.id == turn && item.can_record_preparation_exception) {
            return Err(stale());
        }
        let session = self.session(id)?;
        let scope = session.query.snapshot().filter(|scope| scope.turn == turn && scope.read_only).ok_or_else(stale)?;
        let method = scope.method.filter(|method| method.epochs == *epochs).ok_or_else(stale)?;
        let checked_at = method.missing_file_checked_at.clone().ok_or_else(stale)?;
        Ok((crate::preparation_example::PreparationBlock {
            turn, method: method.revision.clone(), checked_at, project: method.project,
        }, method.evidence.clone()))
    }
    pub fn requery(self:&Arc<Self>,id:RunId,turn:RunId,revision:u64,choice:BuiltinScopeChoice)->Result<DesktopView,UiError>{
        let DesktopView::BuiltinSession{session}=self.read(id)? else{return Err(failed())};
        let previous=session.turns.last().filter(|t|t.id==turn).ok_or_else(failed)?;
        if session.busy||previous.query_scope.as_ref().is_none_or(|s|s.revision!=revision||!s.can_adjust){return Err(error("builtin_query_scope_changed","问题或范围修订已变化，请刷新后重试。"))}
        self.start_question(id,&previous.question,&[],choice,QuestionContinuation::AdjustScope(turn,revision))
    }
    pub fn retry_preparation(self:&Arc<Self>,id:RunId,expected:BuiltinTurnTarget)->Result<DesktopView,UiError>{
        let DesktopView::BuiltinSession{session}=self.read(id)? else{return Err(retry_unavailable())};
        let latest=session.turns.last().filter(|turn|turn.id==expected.turn).ok_or_else(retry_unavailable)?;
        let scope=latest.query_scope.as_ref().filter(|scope|scope.revision==expected.scope_revision).ok_or_else(retry_unavailable)?;
        self.start_question(id,&latest.question,&[],scope.choice.clone(),QuestionContinuation::Retry(expected))
    }
}
impl Drop for DesktopPi {
    fn drop(&mut self) {
        self.invalidate();
    }
}
