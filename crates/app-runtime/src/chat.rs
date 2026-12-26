//! Read-only questions use real RET handles and the single policy/budget egress
//! port. Question bodies, answers and active work stay in bounded RAM.
use crate::codex_dispatch::*;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_execution::{BackendDraft, CodexWorkMode};
use memoweave_ingestion::*;
use memoweave_memory::RuleContext;
use memoweave_model_gateway::{egress::EgressGateway, *};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_reporting::{ReportAst, ReportBlock, SourceLabel};
use memoweave_retrieval::{
    QuerySpec,
    cache::{ContextHandle, ContextInput},
    context_builder::*,
    fulltext::FulltextQuery,
    hybrid::HybridQuery,
};
use memoweave_understanding::context::ContextRead;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone)]
pub struct ChatAuthority {
    pub context: ContextState,
    pub allowed: bool,
    /// None means this newly minted question run only.
    pub retrieval_scope: Option<UseScope>,
    pub project: Option<EntityId>,
    pub foreground: Option<ContextRead>,
}
pub type ChatAuthorityPort = Arc<dyn Fn() -> ChatAuthority + Send + Sync>;
/// Composition must mint and close real LIF temporary scopes. A close returning
/// an error is retained as pending cleanup, never advertised as physical erase.
pub type BeginChatRun = Arc<dyn Fn(&[RunId]) -> Result<RunId, UiError> + Send + Sync>;
pub type EndChatRun = Arc<dyn Fn(RunId) -> Result<(), UiError> + Send + Sync>;
pub type ChatRunGate = Arc<dyn Fn(RunId) -> bool + Send + Sync>;
pub type AdmitChatSource = Arc<dyn Fn(&SourceRecord) -> Result<(), UiError> + Send + Sync>;
pub type ResolveChatInputs =
    Arc<dyn Fn(RunId, &[RunId], &Epochs) -> Result<Vec<ContextInput>, UiError> + Send + Sync>;
/// Resolve optional local recall for this actual attempt. The Root receives the
/// live work permit and message cancellation signal, never a serialized grant.
pub type ChatSemanticProvider = Arc<
    dyn Fn(
            &BuildRequest,
            Arc<AtomicBool>,
            Option<crate::work_registry::WorkPermit>,
        ) -> Result<Option<Arc<dyn ModelProvider>>, UiError>
        + Send
        + Sync,
>;
pub type CodexWorkspaceState = Arc<Mutex<(CodexExecutionMode, Option<PathBuf>)>>;
pub type ChatStreamEventSink = Arc<dyn Fn(serde_json::Value) + Send + Sync>;
pub type ChatAuthEventSink = Arc<dyn Fn(bool, Option<&str>, Option<&str>) + Send + Sync>;
const MAX_THINKING_SUMMARY_CHARS: usize = 8_000;

fn append_thinking_capped(slot: &mut Option<String>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    let buf = slot.get_or_insert_with(String::new);
    let existing = buf.chars().count();
    let remaining = MAX_THINKING_SUMMARY_CHARS.saturating_sub(existing);
    if remaining == 0 {
        return;
    }
    for ch in delta.chars().take(remaining) {
        buf.push(ch);
    }
}
/// Builds the KBG lookup query for a chat turn. Resolves multi-turn anaphora/follow-ups from both
/// the immediately preceding user question AND salient entities introduced in the prior assistant
/// answer (e.g. Turn 1 A: "由何志远负责" -> Turn 2 Q: "他还有什么工作？"), while avoiding topic
/// pollution when the new question is already self-contained with its own distinctive entities.
pub(crate) fn build_multiturn_kb_query(
    question: &str,
    history: &[ChatHistoryTurn],
) -> String {
    let q = question.trim();
    if q.is_empty() || history.is_empty() {
        return q.to_owned();
    }
    if crate::kb_context::is_broad_recency_work_query(q)
        || crate::kb_context::is_period_focused_query(q)
    {
        return q.to_owned();
    }
    const FOLLOWUP_MARKERS: &[&str] = &[
        "它", "他", "她", "其", "这个", "那个", "这位", "那位", "上述", "呢", "由谁", "多少",
        "怎么", "哪位", "前面", "上面", "刚才", "该项目", "那份", "它们", "还有", "另外",
        "进一步", "具体", "细节", "展开",
    ];
    let has_followup_cue = FOLLOWUP_MARKERS.iter().any(|m| q.contains(m));
    let (dist_bg, dist_asc) = crate::kb_index::extract_distinctive_terms(q);
    let dist_count = dist_bg.len() + dist_asc.len();
    // Self-contained topic-switch guard: if the question has >= 2 distinctive entity terms of its
    // own AND no anaphoric/follow-up cue (e.g. "启明零信任网关供应商是谁？"), do NOT pollute it
    // with the previous turn's unrelated topic or historical date.
    let is_followup = has_followup_cue || (q.chars().count() <= 24 && dist_count <= 1);
    if !is_followup {
        return q.to_owned();
    }
    let Some(last_turn) = history
        .iter()
        .rev()
        .find(|t| !t.question.trim().is_empty() || !t.answer.trim().is_empty())
    else {
        return q.to_owned();
    };
    let prev_q = last_turn.question.trim();
    let prev_a = last_turn.answer.trim();
    let prev_topic: String = prev_q.chars().take(120).collect();
    if !prev_topic.is_empty() && q.contains(prev_topic.as_str()) {
        return q.to_owned();
    }
    // When the follow-up refers back to a person/object introduced in the assistant's reply
    // (e.g. "他"/"她"/"这位"/"那位"/"这个"/"那个"/"还有"), include a concise slice of the prior answer too.
    const ANSWER_COREF_CUES: &[&str] = &["他", "她", "这位", "那位", "这个", "那个", "上述", "刚才", "还有"];
    let needs_answer_ctx = !prev_a.is_empty()
        && ANSWER_COREF_CUES.iter().any(|c| q.contains(c));
    if needs_answer_ctx {
        let ans_snippet: String = prev_a
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(120)
            .collect();
        if !prev_topic.is_empty() && !ans_snippet.is_empty() {
            return format!("{prev_topic} {ans_snippet} {q}");
        } else if !ans_snippet.is_empty() {
            return format!("{ans_snippet} {q}");
        }
    }
    if prev_topic.is_empty() {
        q.to_owned()
    } else {
        format!("{prev_topic} {q}")
    }
}

pub struct ChatConfig {
    pub authority: ChatAuthorityPort,
    pub begin_run: BeginChatRun,
    pub end_run: EndChatRun,
    pub invalidate_run: EndChatRun,
    pub run_live: ChatRunGate,
    pub admit_source: AdmitChatSource,
    pub resolve_inputs: ResolveChatInputs,
    pub work_registry: Option<Arc<crate::work_registry::RootWorkRegistry>>,
    pub device: DeviceId,
    pub question_resource: Resource,
    pub counter: Arc<dyn TextTokenCounter>,
    pub semantic_provider: ChatSemanticProvider,
    pub default_workspace: PathBuf,
    pub workspace_state: CodexWorkspaceState,
    pub on_stream: Option<ChatStreamEventSink>,
}
struct Message {
    notice: Option<Arc<memoweave_notifications::Producer>>,
    session_id: Option<String>,
    digest: String,
    run: RunId,
    epochs: Epochs,
    foreground_generation: u64,
    expires_ms: i64,
    attempt: JobId,
    cancel: Arc<AtomicBool>,
    working: bool,
    closed: bool,
    cleanup_pending: bool,
    handle: Option<ContextHandle>,
    request: Option<BuildRequest>,
    project: Option<EntityId>,
    query_revision: u32,
    execution_mode: CodexExecutionMode,
    reply: Option<ContextModelReply>,
    markdown: Option<String>,
    thinking_summary: Option<String>,
    tool_steps: Vec<CodexToolStep>,
    pending_approval: Option<CodexApprovalRequest>,
    approval_signal: Arc<(Mutex<Option<(String, bool)>>, Condvar)>,
    citations: Vec<ChatCitation>,
    cross_modal_evidence: Vec<CrossModalEvidenceItem>,
    cross_modal_links: Vec<CrossModalLink>,
    decision_evolutions: Vec<DecisionEvolution>,
    open_commitments: Vec<OpenCommitment>,
    followups: Vec<String>,
    status: String,
    detail: String,
    error_code: Option<String>,
    error_detail: Option<String>,
}
impl Drop for Message {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.approval_signal.1.notify_all();
        self.detail.zeroize();
        if let Some(md) = &mut self.markdown {
            md.zeroize();
        }
        if let Some(th) = &mut self.thinking_summary {
            th.zeroize();
        }
        for citation in &mut self.citations {
            citation.text.zeroize();
        }
        for ev in &mut self.cross_modal_evidence {
            ev.excerpt.zeroize();
        }
        for evo in &mut self.decision_evolutions {
            evo.summary.zeroize();
            evo.previous.excerpt.zeroize();
            evo.latest.excerpt.zeroize();
        }
        for oc in &mut self.open_commitments {
            oc.text.zeroize();
            oc.evidence_quote.zeroize();
        }
        for fu in &mut self.followups {
            fu.zeroize();
        }
    }
}
impl Message {
    fn clear_response(&mut self) {
        self.reply = None;
        if let Some(mut md) = self.markdown.take() {
            md.zeroize();
        }
        if let Some(mut th) = self.thinking_summary.take() {
            th.zeroize();
        }
        self.tool_steps.clear();
        self.pending_approval = None;
        for citation in &mut self.citations {
            citation.text.zeroize();
        }
        self.citations.clear();
        for ev in &mut self.cross_modal_evidence {
            ev.excerpt.zeroize();
        }
        self.cross_modal_evidence.clear();
        self.cross_modal_links.clear();
        for evo in &mut self.decision_evolutions {
            evo.summary.zeroize();
            evo.previous.excerpt.zeroize();
            evo.latest.excerpt.zeroize();
        }
        self.decision_evolutions.clear();
        for oc in &mut self.open_commitments {
            oc.text.zeroize();
            oc.evidence_quote.zeroize();
        }
        self.open_commitments.clear();
        for fu in &mut self.followups {
            fu.zeroize();
        }
        self.followups.clear();
        self.error_code = None;
        self.error_detail = None;
    }
}

fn source_kind_modality(kind: &SourceKind) -> &'static str {
    match kind {
        SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio => "voice",
        SourceKind::Screen | SourceKind::ImportedImage => "screen",
        SourceKind::ImportedDocument | SourceKind::UserCorrection | SourceKind::AgentArtifact => {
            "document"
        }
    }
}

fn record_shanghai_date_time(
    record: &SourceRecord,
) -> (Option<String>, Option<String>, Option<String>) {
    let ts_ms = match &record.time.occurred {
        OccurrenceTime::Known { at } => at.utc.timestamp_millis(),
        OccurrenceTime::Interval { range } => range.start.utc.timestamp_millis(),
        OccurrenceTime::Unknown { .. } => record.time.captured_at.utc.timestamp_millis(),
    };
    if let Some((_, _, _, date, time)) = crate::folder_organizer::shanghai_ymd_hm(ts_ms) {
        let at = format!("{date} {time}");
        (Some(date), Some(time), Some(at))
    } else {
        (None, None, None)
    }
}

fn map_subgraph_insights(
    sub: Option<&crate::kb_context::KbContextSubgraph>,
) -> (
    Vec<CrossModalEvidenceItem>,
    Vec<CrossModalLink>,
    Vec<DecisionEvolution>,
    Vec<OpenCommitment>,
) {
    let Some(sub) = sub else {
        return (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    };
    let cm_ev: Vec<CrossModalEvidenceItem> = sub
        .cross_modal_evidence
        .iter()
        .map(|e| CrossModalEvidenceItem {
            id: e.id.clone(),
            modality: e.modality.clone(),
            title: e.title.clone(),
            excerpt: e.excerpt.clone(),
            occurred_date: e.occurred_date.clone(),
            occurred_time: e.occurred_time.clone(),
            occurred_ms: e.occurred_ms,
            source_label: e.source_label.clone(),
            citation_tag: e.citation_tag.clone(),
            linked_node_ids: e.linked_node_ids.clone(),
            correlation_reasons: e.correlation_reasons.clone(),
            relevance_score: e.relevance_score,
        })
        .collect();
    let cm_links: Vec<CrossModalLink> = sub
        .cross_modal_links
        .iter()
        .map(|l| CrossModalLink {
            modality_a: l.modality_a.clone(),
            item_a_id: l.item_a_id.clone(),
            modality_b: l.modality_b.clone(),
            item_b_id: l.item_b_id.clone(),
            reason: l.reason.clone(),
            time_delta_minutes: l.time_delta_minutes,
        })
        .collect();
    let dec_evos: Vec<DecisionEvolution> = sub
        .decision_evolutions
        .iter()
        .map(|d| DecisionEvolution {
            subject: d.subject.clone(),
            dimension: d.dimension.clone(),
            status: d.status.clone(),
            previous: DecisionSnapshot {
                id: d.previous.id.clone(),
                title: d.previous.title.clone(),
                date: d.previous.date.clone(),
                modality: d.previous.modality.clone(),
                value: d.previous.value.clone(),
                excerpt: d.previous.excerpt.clone(),
            },
            latest: DecisionSnapshot {
                id: d.latest.id.clone(),
                title: d.latest.title.clone(),
                date: d.latest.date.clone(),
                modality: d.latest.modality.clone(),
                value: d.latest.value.clone(),
                excerpt: d.latest.excerpt.clone(),
            },
            summary: d.summary.clone(),
        })
        .collect();
    let open_commits: Vec<OpenCommitment> = sub
        .open_commitments
        .iter()
        .map(|c| OpenCommitment {
            id: c.id.clone(),
            text: c.text.clone(),
            owner: c.owner.clone(),
            due_hint: c.due_hint.clone(),
            subject: c.subject.clone(),
            source_id: c.source_id.clone(),
            source_label: c.source_label.clone(),
            modality: c.modality.clone(),
            occurred_date: c.occurred_date.clone(),
            evidence_quote: c.evidence_quote.clone(),
            confidence: c.confidence,
        })
        .collect();
    (cm_ev, cm_links, dec_evos, open_commits)
}

/// Fail-closed egress-policy gate for voice bookmarks fed into `chat.rs` KBG context:
/// 1. Any non-empty `source_id` MUST parse as a `SourceRef` and resolve to a `LongTerm` record
///    permitted by `permit_record` (never fails open on unparseable/missing IDs).
/// 2. Any non-empty `timeline_entry_id` not already in the active `allowed_tls` set MUST resolve
///    via `kb.get_timeline_entry` to a non-deleted, non-archived entry permitted by `allow_tl`.
fn chat_bookmark_permitted(
    kb: &crate::kb_store::KbStore,
    sources: &SourceStore,
    permit_record: &dyn Fn(&SourceRecord) -> bool,
    allow_tl: &dyn Fn(&crate::kb_store::StoredTimelineEntry) -> bool,
    sid: Option<&str>,
    tid: Option<&str>,
    allowed_tls: &std::collections::BTreeSet<String>,
) -> bool {
    if let Some(sid) = sid.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(sref) = crate::kb_retrieval_bridge::parse_source_ref_key(sid) else {
            return false;
        };
        let permitted = sources
            .current(&sref, &UseScope::LongTerm)
            .ok()
            .is_some_and(|rec| rec.use_scope == UseScope::LongTerm && permit_record(&rec));
        if !permitted {
            return false;
        }
    }
    if let Some(tid) = tid.map(str::trim).filter(|s| !s.is_empty())
        && !allowed_tls.contains(tid)
    {
        let Some(eid) = uuid::Uuid::parse_str(tid)
            .ok()
            .and_then(|u| EntityId::try_from(u).ok())
        else {
            return false;
        };
        let Ok(Some(entry)) = kb.get_timeline_entry(eid) else {
            return false;
        };
        let archived = kb
            .list_archives()
            .ok()
            .and_then(|a| a.get(&("timeline".into(), tid.to_owned())).map(|v| v.archived))
            .unwrap_or(false);
        if entry.deleted || entry.entry_type == "tombstone" || archived || !allow_tl(&entry) {
            return false;
        }
    }
    true
}
pub struct RootChatService {
    sources: Arc<SourceStore>,
    builder: Arc<ContextBuilder>,
    transport: Arc<CodexTransport>,
    gateway: Arc<EgressGateway>,
    config: ChatConfig,
    messages: Mutex<BTreeMap<RunId, Message>>,
    notifications: Mutex<Option<memoweave_notifications::SharedCenter>>,
    kb: Mutex<Option<Arc<crate::kb_store::KbStore>>>,
    memory: Mutex<Option<Arc<memoweave_memory::MemoryRepository>>>,
    fulltext: Mutex<Option<Arc<memoweave_retrieval::FulltextIndex>>>,
    semantic: Mutex<Option<Arc<memoweave_retrieval::semantic::SemanticIndex>>>,
    desktop_semantic: Mutex<Option<Arc<crate::desktop_semantic::DesktopSemantic>>>,
    perception: Mutex<Option<Arc<crate::perception_policy::PerceptionStore>>>,
    profile_dir: Mutex<Option<PathBuf>>,
    app_control_root: Mutex<Option<std::sync::Weak<crate::desktop_root::DesktopRoot>>>,
    harness_id: Mutex<String>,
    on_auth_event: Mutex<Option<ChatAuthEventSink>>,
}
fn stale() -> UiError {
    error("chat_unavailable", "问题或相关来源已失效，请重新查询。")
}
fn format_send_failure(
    run: RunId,
    attempt: JobId,
    failure: ContextCallFailure,
) -> (String, Option<String>, Option<String>) {
    use memoweave_model_gateway::egress::EgressError;
    let detail = failure
        .detail
        .as_deref()
        .and_then(memoweave_execution::sanitize_error_detail);
    let egress_tag = match failure.error {
        EgressError::Disabled => "egress_disabled",
        EgressError::Invalid => "egress_invalid",
        EgressError::Revoked => "egress_revoked",
        EgressError::AlreadyAttempted => "egress_already_attempted",
        EgressError::UnknownOutcome => "egress_unknown_outcome",
        EgressError::Budget => "egress_budget",
    };
    let code = failure.code.clone().or_else(|| Some(egress_tag.into()));
    eprintln!(
        "memoweave: chat_send_failed run={run} attempt={attempt} egress={egress_tag} code={:?} detail={:?} not_sent={}",
        code, detail, failure.confirmed_not_sent
    );
    let msg = match (&failure.error, failure.code.as_deref()) {
        (EgressError::Budget, _) => "本次回答已触达本机调用额度上限，请前往「设置 → 模型与对话 → 外部代理」提高本机调用额度上限、切换为「不限额度（订阅制推荐）」或点击「清零计数」后重试。",
        (EgressError::Disabled, _) => "外部代理当前未启用，请前往「设置 → 模型与对话 → 外部代理」开启后再试。",
        (_, Some("missing_authentication" | "auth_expired" | "auth_failed" | "unauthorized")) => {
            "外部代理登录或鉴权已失效，请前往「设置 → 模型与对话 → 外部代理」点击「重新登录」完成授权后再试。"
        }
        (_, Some("rate_limited")) => "模型服务当前请求过于频繁触发限流，请稍候 1–2 分钟后重试。",
        (_, Some(
            "timeout" | "turn_timeout" | "get_state_timeout" | "get_available_models_timeout"
            | "set_model_timeout" | "set_thinking_level_timeout" | "bridge_deadline_no_terminal",
        )) => "外部代理本轮响应超时，请检查网络或稍后重试。",
        (_, Some("connection_closed" | "bridge_disconnected_no_terminal" | "process_exited")) => {
            "外部代理进程意外断开，请稍后重试。"
        }
        (_, Some("bridge_spawn_failed" | "bridge_transport_failed" | "bridge_unavailable")) => {
            "本地外部代理桥接服务暂未就绪，请前往「设置 → 模型与对话 → 外部代理」重新检测后再试。"
        }
        (_, Some(
            "backend_changed"
            | "backend_configuration_changed"
            | "bridge_backend_mismatch"
            | "incompatible_protocol_digest"
            | "executable_changed",
        )) => "外部代理模型或环境配置已变化，请前往「设置 → 模型与对话 → 外部代理」重新检测并选择。",
        (_, Some("sandbox_not_confirmed" | "thread_scope_not_confirmed")) => {
            "外部代理当前工作区隔离策略校验未通过，建议切换为「只读模式」或检查工作目录权限后重试。"
        }
        (_, Some(
            "foreign_instruction_sources"
            | "enabled_mcp_configuration"
            | "mcp_capabilities_exposed",
        )) => "外部代理存在未受控的附加配置，为保护本机安全已拦截本次调用，请检查外部代理配置后重试。",
        (_, Some("invalid_workspace")) => "当前选定的工作目录不可用，请重新选择有效的本地目录后再试。",
        (_, Some(
            "invalid_output"
            | "invalid_final_json"
            | "invalid_final_size"
            | "invalid_generated_envelope"
            | "missing_generated_envelope"
            | "unexpected_native_item",
        )) => "外部代理本轮返回内容格式异常，请重新发送问题重试。",
        (EgressError::Revoked, None) => "外部代理授权或上下文已变化，请重试。",
        _ => "本次回答未完成，请核对外部代理连接、授权或额度后重试。",
    };
    (msg.to_owned(), code, detail)
}
fn evidence_display(text: &str, kind: Option<&SourceKind>) -> String {
    if kind == Some(&SourceKind::UserCorrection)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
        && value["action"] == "confirm_scoped_memory_rule"
        && let Ok(command) =
            serde_json::from_value::<memoweave_memory::RuleWrite>(value["command"].clone())
        && command
            .confirmation()
            .is_ok_and(|canonical| canonical == text)
    {
        let meaning = match &command.value {
            memoweave_memory::RuleValue::Term {
                expression,
                meaning,
            } => format!("术语“{expression}”的含义：{meaning}。"),
            memoweave_memory::RuleValue::Preference {
                instruction,
                condition,
                ..
            } => format!("处理约定：{instruction}。适用条件：{condition}。"),
        };
        let scope = if matches!(command.scope, memoweave_memory::MeaningScope::General) {
            "通用约定"
        } else {
            "仅在用户确认的范围内适用"
        };
        return format!(
            "用户确认的结构化记录：{meaning}\n{scope}。确认时间：{}。\n约定本身不证明工作已提交或完成。",
            command.known_at.utc.to_rfc3339()
        );
    }
    text.into()
}
impl RootChatService {
    pub fn new(
        sources: Arc<SourceStore>,
        builder: Arc<ContextBuilder>,
        transport: Arc<CodexTransport>,
        gateway: Arc<EgressGateway>,
        config: ChatConfig,
    ) -> Result<Arc<Self>, UiError> {
        if config.question_resource.channel != Channel::TextInput
            || config.question_resource.id.is_empty()
        {
            return Err(error("chat_not_ready", "问题输入服务尚未配置。"));
        }
        Ok(Arc::new(Self {
            sources,
            builder,
            transport,
            gateway,
            config,
            messages: Mutex::new(BTreeMap::new()),
            notifications: Mutex::new(None),
            kb: Mutex::new(None),
            memory: Mutex::new(None),
            fulltext: Mutex::new(None),
            semantic: Mutex::new(None),
            desktop_semantic: Mutex::new(None),
            perception: Mutex::new(None),
            profile_dir: Mutex::new(None),
            app_control_root: Mutex::new(None),
            harness_id: Mutex::new(String::new()),
            on_auth_event: Mutex::new(None),
        }))
    }
    pub(crate) fn observe_app_control(
        &self,
        root: std::sync::Weak<crate::desktop_root::DesktopRoot>,
    ) {
        if let Ok(mut slot) = self.app_control_root.lock() {
            *slot = Some(root);
        }
    }
    pub(crate) fn observe_harness_auth(&self, harness_id: &str, on_auth: ChatAuthEventSink) {
        if let Ok(mut g) = self.harness_id.lock() {
            *g = harness_id.to_owned();
        }
        if let Ok(mut g) = self.on_auth_event.lock() {
            *g = Some(on_auth);
        }
    }
    fn notify_auth_event(&self, succeeded: bool, code: Option<&str>, detail: Option<&str>) {
        if let Ok(g) = self.on_auth_event.lock()
            && let Some(cb) = g.as_ref()
        {
            cb(succeeded, code, detail);
        }
    }
    fn record_turn_telemetry(
        &self,
        latency_ms: u64,
        input_tokens: u64,
        output_tokens: u64,
        succeeded: bool,
        warm_reused: bool,
    ) {
        let Some(kb) = self.kb.lock().ok().and_then(|g| g.clone()) else {
            return;
        };
        let harness = self
            .harness_id
            .lock()
            .ok()
            .map(|g| g.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.transport.backend_id().to_owned());
        let _ = kb.record_turn_telemetry(&crate::usage_telemetry::TurnTelemetryRecord {
            occurred_ms: None,
            harness,
            model: self.transport.model_name().to_owned(),
            reasoning: self.transport.reasoning_level().unwrap_or("").to_owned(),
            input_tokens,
            output_tokens,
            latency_ms,
            succeeded,
            warm_reused,
        });
    }
    pub(crate) fn observe_retrieval(
        &self,
        fulltext: Arc<memoweave_retrieval::FulltextIndex>,
        semantic: Arc<memoweave_retrieval::semantic::SemanticIndex>,
        desktop_semantic: Arc<crate::desktop_semantic::DesktopSemantic>,
    ) {
        if let Ok(mut g) = self.fulltext.lock() {
            *g = Some(fulltext);
        }
        if let Ok(mut g) = self.semantic.lock() {
            *g = Some(semantic);
        }
        if let Ok(mut g) = self.desktop_semantic.lock() {
            *g = Some(desktop_semantic);
        }
    }
    pub fn observe_notifications(&self, center: memoweave_notifications::SharedCenter) {
        if let Ok(mut current) = self.notifications.lock() {
            *current = Some(center);
        }
    }
    pub(crate) fn observe_kb(&self, kb: Arc<crate::kb_store::KbStore>) {
        if let Ok(mut current) = self.kb.lock() {
            *current = Some(kb);
        }
    }
    pub(crate) fn observe_memory(&self, memory: Arc<memoweave_memory::MemoryRepository>) {
        if let Ok(mut current) = self.memory.lock() {
            *current = Some(memory);
        }
    }
    pub(crate) fn observe_perception(
        &self,
        perception: Arc<crate::perception_policy::PerceptionStore>,
        profile_dir: PathBuf,
    ) {
        if let Ok(mut current) = self.perception.lock() {
            *current = Some(perception);
        }
        if let Ok(mut dir) = self.profile_dir.lock() {
            *dir = Some(profile_dir);
        }
    }
    fn begin_notice(&self, _id: RunId) -> Option<Arc<memoweave_notifications::Producer>> {
        // Foreground interactive chat turns are displayed directly in the active chat pane;
        // avoid spamming the global unread notification bell on every conversation turn.
        None
    }
    pub fn ready(&self) -> bool {
        (self.config.authority)().allowed
    }
    fn current(&self, message: &Message) -> bool {
        let state = (self.config.authority)();
        !message.closed
            && !message.cancel.load(Ordering::Acquire)
            && (self.config.run_live)(message.run)
            && state.allowed
            && state.context.epochs == message.epochs
            && state.context.foreground_generation == message.foreground_generation
            && state.context.now.utc.timestamp_millis() < message.expires_ms
    }
    fn question_with_label(
        &self,
        text: &str,
        label: &str,
        run: RunId,
        state: &ChatAuthority,
        live: &dyn Fn() -> bool,
    ) -> Result<EvidenceRef, UiError> {
        let record = crate::question_source::record(
            text,
            self.config.device,
            self.config.question_resource.clone(),
            run,
            state.context.epochs.clone(),
            state.context.now.clone(),
            label,
        );
        crate::question_source::publish(
            &self.sources,
            record,
            text,
            self.config.admit_source.as_ref(),
            live,
        )
    }
    fn question(
        &self,
        text: &str,
        run: RunId,
        state: &ChatAuthority,
        live: &dyn Fn() -> bool,
    ) -> Result<EvidenceRef, UiError> {
        self.question_with_label(text, "\u{672c}\u{6b21}\u{63d0}\u{95ee}", run, state, live)
    }
    /// Root request IDs deduplicate retries of the same question. A different
    /// payload with an existing ID is rejected before source creation or egress.
    pub fn send(
        self: &Arc<Self>,
        id: RunId,
        text: &str,
        event_refs: &[EntityId],
    ) -> Result<DesktopView, UiError> {
        self.send_with_inputs_and_history(id, text, event_refs, &[], &[])
    }
    pub fn send_with_inputs(
        self: &Arc<Self>,
        id: RunId,
        text: &str,
        event_refs: &[EntityId],
        input_ids: &[RunId],
    ) -> Result<DesktopView, UiError> {
        self.send_with_inputs_and_history(id, text, event_refs, input_ids, &[])
    }
    pub fn send_with_inputs_and_history(
        self: &Arc<Self>,
        id: RunId,
        text: &str,
        event_refs: &[EntityId],
        input_ids: &[RunId],
        history: &[ChatHistoryTurn],
    ) -> Result<DesktopView, UiError> {
        self.send_with_inputs_history_and_session(id, text, event_refs, input_ids, history, None)
    }
    pub fn send_with_inputs_history_and_session(
        self: &Arc<Self>,
        id: RunId,
        text: &str,
        event_refs: &[EntityId],
        input_ids: &[RunId],
        history: &[ChatHistoryTurn],
        session_id: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let clean_session_id = session_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
            .map(str::to_owned);
        if text.trim().is_empty()
            || text.len() > 16384
            || event_refs.len() > 20
            || input_ids.len() > 8
            || input_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != input_ids.len()
        {
            return Err(error("invalid_question", "请输入问题，或减少本次引用。"));
        }
        let state = (self.config.authority)();
        if !state.allowed {
            return Err(error("chat_not_ready", "Agent或当前授权尚未就绪。"));
        }
        let bounded_history: Vec<ChatHistoryTurn> = history
            .iter()
            .rev()
            .take(10)
            .rev()
            .filter(|t| !t.question.trim().is_empty() || !t.answer.trim().is_empty())
            .map(|t| ChatHistoryTurn {
                question: t.question.chars().take(1200).collect(),
                answer: t.answer.chars().take(1600).collect(),
            })
            .collect();
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(text, event_refs, input_ids, &bounded_history, &clean_session_id))
                    .map_err(|_| stale())?
            )
        );
        let mut messages = self.messages.lock().map_err(|_| stale())?;
        if let Some(old) = messages.get(&id) {
            if old.digest != digest || !self.current(old) {
                return Err(stale());
            }
            return Ok(DesktopView::ChatAccepted { run_id: id });
        }
        if messages.len() >= 32 || messages.values().filter(|m| m.working).count() >= 4 {
            return Err(error("chat_busy", "请等待当前问题，或清除较早的对话。"));
        }
        let run = (self.config.begin_run)(input_ids)?;
        // Native attachment consent may advance POL. No work/source is bound to
        // the earlier authority snapshot after that change.
        let state = (self.config.authority)();
        if !state.allowed {
            let _ = (self.config.end_run)(run);
            return Err(stale());
        }
        let attempt = JobId::new();
        let initial_mode = self
            .config
            .workspace_state
            .lock()
            .map(|s| s.0)
            .unwrap_or_default();
        messages.insert(
            id,
            Message {
                notice: self.begin_notice(id),
                session_id: clean_session_id,
                digest,
                run,
                epochs: state.context.epochs.clone(),
                foreground_generation: state.context.foreground_generation,
                expires_ms: state.context.now.utc.timestamp_millis() + 30 * 60 * 1000,
                attempt,
                cancel: Arc::new(AtomicBool::new(false)),
                working: true,
                closed: false,
                cleanup_pending: false,
                handle: None,
                request: None,
                project: state.project,
                query_revision: 1,
                execution_mode: initial_mode,
                reply: None,
                markdown: None,
                thinking_summary: None,
                tool_steps: vec![],
                pending_approval: None,
                approval_signal: Arc::new((Mutex::new(None), Condvar::new())),
                citations: vec![],
                cross_modal_evidence: vec![],
                cross_modal_links: vec![],
                decision_evolutions: vec![],
                open_commitments: vec![],
                followups: vec![],
                status: "retrieving".into(),
                detail: "正在检索本机工作记忆…".into(),
                error_code: None,
                error_detail: None,
            },
        );
        drop(messages);
        let text = Zeroizing::new(text.to_owned());
        let references = event_refs.to_vec();
        let inputs = input_ids.to_vec();
        let service = self.clone();
        if std::thread::Builder::new()
            .name("memoweave-readonly-question".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    service.work(
                        id,
                        attempt,
                        &text,
                        &references,
                        &inputs,
                        &bounded_history,
                        &state,
                        None,
                    )
                }));
                if outcome.is_err() {
                    service.finish_error(id, attempt, "问题处理被中断，请核对后重试。");
                }
                service.finish_worker(id, attempt);
            })
            .is_err()
        {
            self.finish_error(id, attempt, "问题处理暂时无法启动。");
            self.finish_worker(id, attempt);
            self.close(id)?;
            return Err(error("chat_busy", "问题处理暂时无法启动。"));
        }
        Ok(DesktopView::ChatAccepted { run_id: id })
    }
    pub fn requery(
        self: &Arc<Self>,
        id: RunId,
        expected_revision: u32,
        project: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let state = (self.config.authority)();
        let mut all = self.messages.lock().map_err(|_| stale())?;
        if all.values().filter(|m| m.working).count() >= 4 {
            return Err(error("chat_busy", "请等待当前问题处理完成。"));
        }
        let m = all.get_mut(&id).ok_or_else(stale)?;
        if !self.current(m) || m.working || m.query_revision != expected_revision {
            return Err(stale());
        }
        let previous = m.request.as_ref().ok_or_else(stale)?;
        let request = self
            .builder
            .override_project_scope(
                previous.query.lexical.query.query_id,
                expected_revision,
                project,
            )
            .map_err(|_| stale())?;
        let attempt = JobId::new();
        m.query_revision = request.query.lexical.query.revision;
        m.project = project;
        m.attempt = attempt;
        m.notice = self.begin_notice(id);
        m.clear_response();
        m.handle = None;
        m.working = true;
        m.status = "retrieving".into();
        m.detail = "正在按本次选择的范围重新查询同一问题。".into();
        drop(all);
        let service = self.clone();
        if std::thread::Builder::new()
            .name("memoweave-question-scope".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    service.work(id, attempt, "", &[], &[], &[], &state, Some(request))
                }));
                if outcome.is_err() {
                    service.finish_error(id, attempt, "问题处理被中断，请核对后重试。");
                }
                service.finish_worker(id, attempt);
            })
            .is_err()
        {
            self.finish_error(id, attempt, "问题处理暂时无法启动。");
            self.finish_worker(id, attempt);
            return Err(error("chat_busy", "问题处理暂时无法启动。"));
        }
        Ok(DesktopView::ChatAccepted { run_id: id })
    }
    #[allow(clippy::too_many_arguments)]
    fn work(
        self: &Arc<Self>,
        id: RunId,
        attempt: JobId,
        text: &str,
        event_refs: &[EntityId],
        input_ids: &[RunId],
        history: &[ChatHistoryTurn],
        state: &ChatAuthority,
        rebuilt: Option<BuildRequest>,
    ) {
        if let Ok(all) = self.messages.lock()
            && let Some(message) = all.get(&id)
            && message.attempt == attempt
            && let Some(notice) = &message.notice
        {
            let _ = notice.report(
                memoweave_notifications::State::Running,
                Some(memoweave_notifications::Action::OpenConversation),
            );
        }
        let registered = self.config.work_registry.clone();
        if let Some(registry) = registered {
            let run = self
                .messages
                .lock()
                .ok()
                .and_then(|all| all.get(&id).map(|m| m.run));
            let Some(run) = run else { return };
            let own = Arc::downgrade(self);
            let gate = Arc::new(move || {
                own.upgrade().is_some_and(|service| {
                    service.messages.lock().is_ok_and(|all| {
                        all.get(&id)
                            .is_some_and(|m| m.attempt == attempt && service.current(m))
                    })
                })
            });
            if registry
                .execute_agent(UseScope::RunOnly { run_id: run }, gate, |permit| {
                    self.work_inner(
                        id,
                        attempt,
                        text,
                        event_refs,
                        input_ids,
                        history,
                        state,
                        rebuilt,
                        Some(&permit),
                    )
                })
                .is_err()
            {
                self.finish_error(id, attempt, "问题处理已停止。");
            }
        } else {
            self.work_inner(
                id, attempt, text, event_refs, input_ids, history, state, rebuilt, None,
            );
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn work_inner(
        self: &Arc<Self>,
        id: RunId,
        attempt: JobId,
        text: &str,
        event_refs: &[EntityId],
        input_ids: &[RunId],
        history: &[ChatHistoryTurn],
        state: &ChatAuthority,
        rebuilt: Option<BuildRequest>,
        owned: Option<&crate::work_registry::WorkPermit>,
    ) {
        let live = || {
            owned.is_none_or(|p| p.is_live())
                && self.messages.lock().is_ok_and(|m| {
                    m.get(&id)
                        .is_some_and(|m| m.attempt == attempt && self.current(m))
                })
        };
        let result = (|| -> Result<(), UiError> {
            let (run, cancel, approval_signal) = self
                .messages
                .lock()
                .map_err(|_| stale())?
                .get(&id)
                .map(|m| (m.run, m.cancel.clone(), m.approval_signal.clone()))
                .ok_or_else(stale)?;
            if !live() {
                return Err(stale());
            }
            let request = if let Some(rebuilt) = rebuilt {
                rebuilt
            } else {
                let question = self.question(text, run, state, &live)?;
                let scope = UseScope::RunOnly { run_id: run };
                let mut selected_inputs = (self.config.resolve_inputs)(
                    run,
                    input_ids,
                    &state.context.epochs,
                )?;
                if !history.is_empty() {
                    let mut transcript = String::from("以下是当前对话中此前的问答记录（按时间顺序），请结合这些上下文准确回答用户接下来的追问：\n");
                    for turn in history.iter().rev().take(12).rev() {
                        let q = turn.question.trim();
                        let a = turn.answer.trim();
                        if !q.is_empty() {
                            transcript.push_str("用户：");
                            transcript.push_str(q);
                            transcript.push('\n');
                        }
                        if !a.is_empty() {
                            transcript.push_str("助手：");
                            transcript.push_str(a);
                            transcript.push('\n');
                        }
                    }
                    let trimmed: String = transcript.chars().take(6000).collect();
                    if let Ok(history_ref) = self.question_with_label(
                        &trimmed,
                        "本轮对话上下文",
                        run,
                        state,
                        &live,
                    ) {
                        selected_inputs.push(ContextInput {
                            reference: history_ref,
                            stored_scope: scope.clone(),
                        });
                    }
                }
                BuildRequest {
                    selected_inputs,
                    query: HybridQuery {
                        operation_use_scope: None,
                        input_use_scope: None,
                        lexical: FulltextQuery {
                            query: QuerySpec {
                                schema_version: 1,
                                query_id: run,
                                revision: 1,
                                text: text.into(),
                                event_refs: vec![],
                                project_hint: state.project,
                                period: None,
                                known_at: None,
                                use_scope: state
                                    .retrieval_scope
                                    .clone()
                                    .unwrap_or_else(|| scope.clone()),
                            },
                            processing_epochs: state.context.epochs.clone(),
                            limit: 20,
                        },
                        valid_at: state.context.now.clone(),
                        known_at: state.context.now.clone(),
                        task_ids: vec![],
                        object_ids: vec![],
                        work_events: event_refs.to_vec(),
                        relation_hops: 2,
                        query_source: None,
                        ephemeral_query: false,
                    },
                    question,
                    question_scope: scope.clone(),
                    operation_scope: scope,
                    current_context: state.foreground.clone(),
                    rule_context: RuleContext::default(),
                    token_budget: 12000,
                }
            };
            {
                let mut all = self.messages.lock().map_err(|_| stale())?;
                let message = all.get_mut(&id).ok_or_else(stale)?;
                if message.attempt != attempt || !self.current(message) {
                    return Err(stale());
                }
                message.request = Some(request.clone());
            }
            let semantic =
                (self.config.semantic_provider)(&request, cancel.clone(), owned.cloned())?;
            let allow_kb = request.query.lexical.query.use_scope == UseScope::LongTerm;
            let raw_kb_question = request.query.lexical.query.text.clone();
            let kb_query_text = if allow_kb {
                build_multiturn_kb_query(&raw_kb_question, history)
            } else {
                String::new()
            };
            let operation_scope = request.operation_scope.clone();
            let built = self
                .builder
                .build_with_source_filter(
                    request,
                    self.config.counter.as_ref(),
                    semantic.as_deref(),
                    Some(&|record| {
                        self.gateway.permits_resource(
                            &record.resource,
                            &operation_scope,
                            ContextPurpose::ReadOnlyQuestion.name(),
                        )
                    }),
                )
                .map_err(|_| stale())?;
            let handle = match built {
                BuildOutcome::Ready(handle) => handle,
                BuildOutcome::Clarification { message, .. }
                | BuildOutcome::StagedRetrieval {
                    reason: message, ..
                } => {
                    let mut all = self.messages.lock().map_err(|_| stale())?;
                    let m = all.get_mut(&id).ok_or_else(stale)?;
                    if !self.current(m) {
                        return Err(stale());
                    }
                    m.status = "clarification".into();
                    m.detail = message;
                    return Ok(());
                }
            };
            let project = self
                .builder
                .materialize(&handle)
                .map_err(|_| stale())?
                .project;
            let (exec_mode, custom_ws) = self
                .config
                .workspace_state
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            let mut _retrieval_bridge_guard: Option<crate::kb_retrieval_bridge::RetrievalBridgeHandle> = None;
            let kb_arc = self.kb.lock().ok().and_then(|g| g.clone());
            let mem_arc = self.memory.lock().ok().and_then(|g| g.clone());
            let pcp_arc = self.perception.lock().ok().and_then(|g| g.clone());
            let prof_dir = self.profile_dir.lock().ok().and_then(|g| g.clone());
            let allow_visual = allow_kb
                && pcp_arc
                    .as_ref()
                    .is_some_and(|p| p.policy().allow_visual_chat_context);
            let turn_visuals = if allow_visual {
                prof_dir.map(|d| {
                    Arc::new(Mutex::new(crate::visual_context::TurnVisualsDir::new(
                        &d, run,
                    )))
                })
            } else {
                None
            };
            let svc_thinking = Arc::downgrade(self);
            let stream_thinking = self.config.on_stream.clone();
            let on_thinking_cb: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |delta| {
                if delta.is_empty() {
                    return;
                }
                if let Some(svc) = svc_thinking.upgrade()
                    && let Ok(mut all) = svc.messages.lock()
                    && let Some(m) = all.get_mut(&id)
                    && m.attempt == attempt
                    && !m.closed
                {
                    append_thinking_capped(&mut m.thinking_summary, &delta);
                    if let Some(cb) = &stream_thinking {
                        let mut evt = serde_json::json!({
                            "kind": "thinking_delta",
                            "id": id,
                            "delta": delta,
                            "text": delta,
                        });
                        if let Some(sid) = &m.session_id {
                            evt["session_id"] = serde_json::json!(sid);
                        }
                        cb(evt);
                    }
                }
            });
            let app_control_weak = self
                .app_control_root
                .lock()
                .ok()
                .and_then(|g| g.clone());
            let should_start_bridge = allow_kb || app_control_weak.is_some();
            let retrieval_bridge_spec = if should_start_bridge {
                let gw = self.gateway.clone();
                let op_scope = operation_scope.clone();
                let fts_arc = self.fulltext.lock().ok().and_then(|g| g.clone());
                let sem_arc = self.semantic.lock().ok().and_then(|g| g.clone());
                let ds_arc = self.desktop_semantic.lock().ok().and_then(|g| g.clone());
                let sem_search: Option<crate::kb_retrieval_bridge::BridgeSemanticSearchFn> =
                    ds_arc.map(|ds| {
                        Arc::new(move |q: &str, lim: usize| {
                            ds.search(q, lim.clamp(1, 64) as u32, None)
                                .map(|r| r.hits)
                                .unwrap_or_default()
                        }) as crate::kb_retrieval_bridge::BridgeSemanticSearchFn
                    });
                let bridge_scope = if allow_kb {
                    UseScope::LongTerm
                } else {
                    UseScope::RunOnly { run_id: run }
                };
                let handle = crate::kb_retrieval_bridge::RetrievalBridgeHandle::start(
                    crate::kb_retrieval_bridge::RetrievalBridgeConfig {
                        sources: self.sources.clone(),
                        memory: mem_arc.clone(),
                        kb: kb_arc.clone(),
                        fulltext: fts_arc,
                        semantic: sem_arc,
                        semantic_search: sem_search,
                        processing_epochs: Some(state.context.epochs.clone()),
                        retrieval_scope: bridge_scope,
                        permit_source: Arc::new(move |record| {
                            gw.permits_resource(
                                &record.resource,
                                &op_scope,
                                ContextPurpose::ReadOnlyQuestion.name(),
                            )
                        }),
                        allowed_source_ids: None,
                        max_calls: 16,
                        allow_visual_chat_context: allow_visual,
                        perception: pcp_arc.clone(),
                        turn_visuals: turn_visuals.clone(),
                        app_control_root: app_control_weak.clone(),
                        allow_high_risk: false,
                    },
                );
                let spec = handle.as_ref().map(|h| h.spec());
                _retrieval_bridge_guard = handle;
                spec
            } else {
                None
            };
            let delta_filter =
                Arc::new(Mutex::new(crate::chat_followups::FollowupStreamFilter::new()));
            let work_options = match exec_mode {
                CodexExecutionMode::ReadOnly => {
                    // Decouple host shell/file execution permissions from MemoWeave's controlled
                    // loopback bridge: when AppControl or KB bridge is available, expose ONLY
                    // MemoWeave's controlled tools (`allow_high_risk = false`) while keeping host
                    // shell/file tools strictly disabled (`CodexWorkMode::ReadOnly`).
                    if retrieval_bridge_spec.is_some() && app_control_weak.is_some() {
                        let _ = std::fs::create_dir_all(&self.config.default_workspace);
                        let target_ws = crate::native_batch::validate_local_directory(
                            &self.config.default_workspace,
                        )?;
                        let svc_activity = Arc::downgrade(self);
                        let svc_delta = Arc::downgrade(self);
                        let stream_step = self.config.on_stream.clone();
                        let stream_delta = self.config.on_stream.clone();
                        let delta_filter = delta_filter.clone();
                        Some(WorkDispatchOptions {
                            mode: CodexWorkMode::ReadOnly,
                            workspace_dir: target_ws,
                            retrieval_bridge: retrieval_bridge_spec,
                            on_activity: Arc::new(move |step| {
                                if let Some(svc) = svc_activity.upgrade()
                                    && let Ok(mut all) = svc.messages.lock()
                                    && let Some(m) = all.get_mut(&id)
                                    && m.attempt == attempt
                                    && !m.closed
                                {
                                    if let Some(old) = m.tool_steps.iter_mut().find(|s| !step.id.is_empty() && s.id == step.id) {
                                        *old = step.clone();
                                    } else if m.tool_steps.len() < 64 {
                                        m.tool_steps.push(step.clone());
                                    }
                                    m.detail = step.summary.clone();
                                    if let Some(cb) = &stream_step {
                                        let mut evt = serde_json::json!({
                                            "kind": "step",
                                            "id": id,
                                            "step": step,
                                        });
                                        if let Some(sid) = &m.session_id {
                                            evt["session_id"] = serde_json::json!(sid);
                                        }
                                        cb(evt);
                                    }
                                }
                            }),
                            on_delta: Some(Arc::new(move |delta| {
                                if delta.is_empty() {
                                    return;
                                }
                                let visible = delta_filter
                                    .lock()
                                    .map(|mut f| f.push(&delta))
                                    .unwrap_or(delta);
                                if visible.is_empty() {
                                    return;
                                }
                                if let Some(svc) = svc_delta.upgrade()
                                    && let Ok(mut all) = svc.messages.lock()
                                    && let Some(m) = all.get_mut(&id)
                                    && m.attempt == attempt
                                    && !m.closed
                                {
                                    let buf = m.markdown.get_or_insert_with(String::new);
                                    if buf.len() + visible.len() <= (512 << 10) {
                                        buf.push_str(&visible);
                                    }
                                    m.status = "answering".into();
                                    if let Some(cb) = &stream_delta {
                                        let mut evt = serde_json::json!({
                                            "kind": "delta",
                                            "id": id,
                                            "text": visible,
                                        });
                                        if let Some(sid) = &m.session_id {
                                            evt["session_id"] = serde_json::json!(sid);
                                        }
                                        cb(evt);
                                    }
                                }
                            })),
                            on_thinking: Some(on_thinking_cb.clone()),
                            // Host shell/file approvals are strictly refused in ReadOnly mode.
                            on_approval: Arc::new(|_| Some(false)),
                        })
                    } else {
                        None
                    }
                }
                CodexExecutionMode::RequestApproval | CodexExecutionMode::FullAccess => {
                    let target_ws = match custom_ws {
                        Some(path) => crate::native_batch::validate_local_directory(&path)?,
                        None => {
                            let _ = std::fs::create_dir_all(&self.config.default_workspace);
                            crate::native_batch::validate_local_directory(
                                &self.config.default_workspace,
                            )?
                        }
                    };
                    let svc_activity = Arc::downgrade(self);
                    let svc_approval = Arc::downgrade(self);
                    let svc_delta = Arc::downgrade(self);
                    let stream_step = self.config.on_stream.clone();
                    let stream_delta = self.config.on_stream.clone();
                    let delta_filter = delta_filter.clone();
                    let signal = approval_signal.clone();
                    let permit_cancel = cancel.clone();
                    let work_mode = if exec_mode == CodexExecutionMode::FullAccess {
                        CodexWorkMode::FullAccess
                    } else {
                        CodexWorkMode::RequestApproval
                    };
                    Some(WorkDispatchOptions {
                        mode: work_mode,
                        workspace_dir: target_ws,
                        retrieval_bridge: retrieval_bridge_spec,
                        on_activity: Arc::new(move |step| {
                            if let Some(svc) = svc_activity.upgrade()
                                && let Ok(mut all) = svc.messages.lock()
                                && let Some(m) = all.get_mut(&id)
                                && m.attempt == attempt
                                && !m.closed
                            {
                                if let Some(old) = m.tool_steps.iter_mut().find(|s| !step.id.is_empty() && s.id == step.id) {
                                    *old = step.clone();
                                } else if m.tool_steps.len() < 64 {
                                    m.tool_steps.push(step.clone());
                                }
                                m.detail = step.summary.clone();
                                if let Some(cb) = &stream_step {
                                    let mut evt = serde_json::json!({
                                        "kind": "step",
                                        "id": id,
                                        "step": step,
                                    });
                                    if let Some(sid) = &m.session_id {
                                        evt["session_id"] = serde_json::json!(sid);
                                    }
                                    cb(evt);
                                }
                            }
                        }),
                        on_delta: Some(Arc::new(move |delta| {
                            if delta.is_empty() {
                                return;
                            }
                            let visible = delta_filter
                                .lock()
                                .map(|mut f| f.push(&delta))
                                .unwrap_or(delta);
                            if visible.is_empty() {
                                return;
                            }
                            if let Some(svc) = svc_delta.upgrade()
                                && let Ok(mut all) = svc.messages.lock()
                                && let Some(m) = all.get_mut(&id)
                                && m.attempt == attempt
                                && !m.closed
                            {
                                let buf = m.markdown.get_or_insert_with(String::new);
                                if buf.len() + visible.len() <= (512 << 10) {
                                    buf.push_str(&visible);
                                }
                                m.status = "answering".into();
                                if let Some(cb) = &stream_delta {
                                    let mut evt = serde_json::json!({
                                        "kind": "delta",
                                        "id": id,
                                        "text": visible,
                                    });
                                    if let Some(sid) = &m.session_id {
                                        evt["session_id"] = serde_json::json!(sid);
                                    }
                                    cb(evt);
                                }
                            }
                        })),
                        on_thinking: Some(on_thinking_cb.clone()),
                        on_approval: Arc::new(move |prompt| {
                            let Some(svc) = svc_approval.upgrade() else {
                                return None;
                            };
                            {
                                let Ok(mut slot) = signal.0.lock() else {
                                    return None;
                                };
                                *slot = None;
                            }
                            {
                                let Ok(mut all) = svc.messages.lock() else {
                                    return None;
                                };
                                let Some(m) = all.get_mut(&id) else {
                                    return None;
                                };
                                if m.attempt != attempt || !svc.current(m) {
                                    return None;
                                }
                                m.status = "awaiting_approval".into();
                                m.detail = prompt.summary.clone();
                                m.pending_approval = Some(prompt.clone());
                            }
                            let req_id = prompt.request_id.clone();
                            let decision = loop {
                                let is_alive = !permit_cancel.load(Ordering::Acquire)
                                    && svc.messages.lock().is_ok_and(|all| {
                                        all.get(&id).is_some_and(|m| {
                                            m.attempt == attempt && svc.current(m)
                                        })
                                    });
                                if !is_alive {
                                    break None;
                                }
                                let guard = signal.0.lock().ok()?;
                                if let Some((ref id_match, approve)) = *guard
                                    && id_match == &req_id
                                {
                                    drop(guard);
                                    if let Ok(mut slot) = signal.0.lock() {
                                        *slot = None;
                                    }
                                    break Some(approve);
                                }
                                let _ = signal
                                    .1
                                    .wait_timeout(guard, std::time::Duration::from_millis(100));
                            };
                            if let Ok(mut all) = svc.messages.lock()
                                && let Some(m) = all.get_mut(&id)
                                && m.attempt == attempt
                                && !m.closed
                            {
                                m.pending_approval = None;
                                m.status = "answering".into();
                                m.detail = "正在继续执行并生成回答。".into();
                            }
                            decision
                        }),
                    })
                }
            };
            let kb_subgraph = if allow_kb {
                kb_arc.as_ref().and_then(|kb| {
                    let emb = kb.active_embedder();
                    let permit_rec = |rec: &SourceRecord| -> bool {
                        self.gateway.permits_resource(
                            &rec.resource,
                            &operation_scope,
                            ContextPurpose::ReadOnlyQuestion.name(),
                        )
                    };
                    let allow_tl = |entry: &crate::kb_store::StoredTimelineEntry| -> bool {
                        let refs: Vec<&SourceRef> = entry
                            .source_ref
                            .iter()
                            .chain(entry.extra_source_refs.iter())
                            .collect();
                        if refs.is_empty() {
                            return true;
                        }
                        refs.iter().all(|r| {
                            self.sources
                                .current(r, &UseScope::LongTerm)
                                .ok()
                                .is_some_and(|rec| {
                                    rec.use_scope == UseScope::LongTerm && permit_rec(&rec)
                                })
                        })
                    };
                    let allow_bm = |sid: Option<&str>,
                                    tid: Option<&str>,
                                    allowed_tls: &std::collections::BTreeSet<String>|
                     -> bool {
                        chat_bookmark_permitted(
                            kb,
                            &self.sources,
                            &permit_rec,
                            &allow_tl,
                            sid,
                            tid,
                            allowed_tls,
                        )
                    };
                    let cm_scope = crate::kb_context::cross_modal::CrossModalScope {
                        allow_screen_visuals: allow_visual && pcp_arc.is_some(),
                        allow_sqlite_screen_fallback: false,
                        allow_timeline: Some(&allow_tl),
                        allow_bookmark: Some(&allow_bm),
                    };
                    crate::kb_context::query_kb_context_scoped(
                        kb,
                        if cm_scope.allow_screen_visuals {
                            pcp_arc.as_deref()
                        } else {
                            None
                        },
                        Some(&cm_scope),
                        &kb_query_text,
                        2,
                        10,
                        24,
                        emb.as_deref(),
                    )
                })
            } else {
                None
            };
            let (
                live_cm_evidence,
                live_cm_links,
                live_dec_evolutions,
                live_open_commitments,
            ) = map_subgraph_insights(kb_subgraph.as_ref());
            let kb_c1_summary = match &kb_subgraph {
                Some(sub)
                    if !sub.nodes.is_empty()
                        || !sub.edges.is_empty()
                        || !sub.cross_modal_evidence.is_empty() =>
                {
                    let mut parts = vec![format!(
                        "{} 个知识图谱节点与 {} 条关联",
                        sub.nodes.len(),
                        sub.edges.len()
                    )];
                    if !sub.cross_modal_evidence.is_empty() {
                        parts.push(format!("{} 条跨模态依据", sub.cross_modal_evidence.len()));
                    }
                    if !sub.decision_evolutions.is_empty() {
                        parts.push(format!("{} 条决议演进", sub.decision_evolutions.len()));
                    }
                    if !sub.open_commitments.is_empty() {
                        parts.push(format!("{} 项待跟进承诺", sub.open_commitments.len()));
                    }
                    format!("已核验工作背景（含 {}）", parts.join("、"))
                }
                _ => "已由本地工作服务核验背景摘要。".to_owned(),
            };
            let mut kb_context = kb_subgraph
                .as_ref()
                .and_then(|sub| serde_json::to_value(sub).ok());
            if allow_kb && crate::kb_context::query_has_recency_intent(&raw_kb_question) {
                let today = crate::kb_context::current_shanghai_date();
                let has_recent = kb_subgraph.as_ref().is_some_and(|sub| {
                    sub.nodes
                        .iter()
                        .any(|n| n.recency_status.as_deref() == Some("近期活跃"))
                });
                let guidance =
                    crate::kb_context::temporal_guidance_for_recency(&today, has_recent);
                let obj = kb_context.get_or_insert_with(|| {
                    serde_json::json!({ "nodes": [], "edges": [] })
                });
                if let Some(map) = obj.as_object_mut() {
                    map.insert("current_date".into(), serde_json::json!(today));
                    map.insert("temporal_guidance".into(), serde_json::json!(guidance));
                }
            }
            let user_profile_block = kb_arc
                .as_ref()
                .and_then(|kb| kb.active_user_profile_prompt_block());
            let call = self
                .transport
                .context_call_with_extras(
                    run,
                    attempt,
                    ContextPurpose::ReadOnlyQuestion,
                    self.builder.clone(),
                    handle.clone(),
                    self.sources.clone(),
                    work_options,
                    ContextExtraOptions {
                        kb_context,
                        user_profile_block,
                        allow_visual_chat_context: allow_visual,
                        turn_visuals,
                        on_thinking: Some(on_thinking_cb),
                    },
                )
                .map_err(|_| stale())?;
            let mut quote_budget = 32768usize;
            let citations: Vec<ChatCitation> = call
                .request()
                .sources
                .iter()
                .map(|s| {
                    let record = self
                        .sources
                        .current(&s.source, &UseScope::RunOnly { run_id: run })
                        .or_else(|_| self.sources.current(&s.source, &UseScope::LongTerm))
                        .ok();
                    let display =
                        Zeroizing::new(evidence_display(&s.text, record.as_ref().map(|r| &r.kind)));
                    let quote = if s.artifact_id.starts_with('S') {
                        let q: String = display
                            .chars()
                            .take(4096.min(quote_budget))
                            .collect();
                        quote_budget = quote_budget.saturating_sub(q.chars().count());
                        q
                    } else if s.artifact_id == "C1" {
                        kb_c1_summary.clone()
                    } else {
                        String::new()
                    };
                    let label = if s.artifact_id == "C1" {
                        "已核验工作背景".into()
                    } else if s.artifact_id == "Q1" {
                        "本次提问".into()
                    } else {
                        record
                            .as_ref()
                            .map(|r| r.display_name.clone())
                            .unwrap_or_else(|| "关联来源".into())
                    };
                    let source_kind = if s.artifact_id == "C1" || label == "本轮对话上下文" {
                        Some("context".into())
                    } else if s.artifact_id == "Q1" {
                        Some("question".into())
                    } else {
                        record.as_ref().and_then(|r| {
                            serde_json::to_value(&r.kind)
                                .ok()
                                .and_then(|v| v.as_str().map(str::to_owned))
                        })
                    };
                    let is_evidence = s.artifact_id.starts_with('S')
                        && source_kind.as_deref() != Some("context")
                        && label != "本轮对话上下文";
                    let (modality, occurred_date, occurred_time, occurred_at, citation_tag) =
                        if is_evidence {
                            if let Some(rec) = record.as_ref() {
                                let mod_str = source_kind_modality(&rec.kind);
                                let (od, ot, oat) = record_shanghai_date_time(rec);
                                let tag = crate::kb_context::cross_modal::format_citation_tag(
                                    mod_str,
                                    od.as_deref(),
                                    ot.as_deref(),
                                );
                                (Some(mod_str.to_owned()), od, ot, oat, Some(tag))
                            } else {
                                (None, None, None, None, None)
                            }
                        } else {
                            (None, None, None, None, None)
                        };
                    let correlation_reasons: Vec<String> = if is_evidence
                        && !live_cm_evidence.is_empty()
                    {
                        let lbl_lc = label.trim().to_lowercase();
                        live_cm_evidence
                            .iter()
                            .find(|cm| {
                                let t_lc = cm.title.trim().to_lowercase();
                                !t_lc.is_empty()
                                    && (t_lc == lbl_lc
                                        || (lbl_lc.chars().count() >= 3 && t_lc.contains(&lbl_lc))
                                        || (t_lc.chars().count() >= 3 && lbl_lc.contains(&t_lc)))
                            })
                            .map(|cm| cm.correlation_reasons.clone())
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    ChatCitation {
                        id: s.artifact_id.clone(),
                        label,
                        truncated: s.artifact_id.starts_with('S')
                            && quote.chars().count() < display.chars().count(),
                        text: quote,
                        source_kind,
                        modality,
                        occurred_date,
                        occurred_time,
                        occurred_at,
                        citation_tag,
                        correlation_reasons,
                    }
                })
                .collect();
            {
                let mut all = self.messages.lock().map_err(|_| stale())?;
                let m = all.get_mut(&id).ok_or_else(stale)?;
                if !self.current(m) {
                    return Err(stale());
                }
                m.handle = Some(handle.clone());
                m.project = project;
                m.execution_mode = exec_mode;
                m.cross_modal_evidence = live_cm_evidence;
                m.cross_modal_links = live_cm_links;
                m.decision_evolutions = live_dec_evolutions;
                m.open_commitments = live_open_commitments;
                m.status = "answering".into();
                m.detail = if exec_mode == CodexExecutionMode::ReadOnly {
                    "正在思考并组织回答…".into()
                } else {
                    "正在思考并准备回复…".into()
                };
                if let Some(cb) = &self.config.on_stream {
                    let mut evt = serde_json::json!({
                        "kind": "status",
                        "id": id,
                        "state": "answering",
                        "detail": m.detail,
                    });
                    if let Some(sid) = &m.session_id {
                        evt["session_id"] = serde_json::json!(sid);
                    }
                    if !m.cross_modal_evidence.is_empty() {
                        evt["cross_modal_evidence"] = serde_json::json!(m.cross_modal_evidence);
                    }
                    if !m.cross_modal_links.is_empty() {
                        evt["cross_modal_links"] = serde_json::json!(m.cross_modal_links);
                    }
                    if !m.decision_evolutions.is_empty() {
                        evt["decision_evolutions"] = serde_json::json!(m.decision_evolutions);
                    }
                    if !m.open_commitments.is_empty() {
                        evt["open_commitments"] = serde_json::json!(m.open_commitments);
                    }
                    cb(evt);
                }
            }
            let turn_started = std::time::Instant::now();
            let result = match call.send_detailed(
                &self.gateway,
                owned.map_or(cancel.as_ref(), |p| p.cancellation()),
            ) {
                Ok(res) => {
                    let latency_ms = turn_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    if !matches!(res.reply, ContextModelReply::Stopped) {
                        self.notify_auth_event(true, None, None);
                        self.record_turn_telemetry(
                            latency_ms,
                            res.input_tokens,
                            res.output_tokens,
                            true,
                            res.warm_reused,
                        );
                    }
                    res
                }
                Err(failure) => {
                    drop(_retrieval_bridge_guard);
                    let latency_ms = turn_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    let warm_reused = failure.warm_reused;
                    let (msg, code, detail) = format_send_failure(run, attempt, failure);
                    self.notify_auth_event(false, code.as_deref(), detail.as_deref());
                    self.record_turn_telemetry(latency_ms, 0, 0, false, warm_reused);
                    self.finish_error_detailed(id, attempt, &msg, code, detail);
                    return Ok(());
                }
            };
            drop(_retrieval_bridge_guard);
            let trailing_delta = delta_filter
                .lock()
                .map(|mut f| f.finish())
                .unwrap_or_default();
            let mut all = self.messages.lock().map_err(|_| stale())?;
            let m = all.get_mut(&id).ok_or_else(stale)?;
            if !self.current(m) || m.attempt != attempt {
                return Err(stale());
            }
            if !trailing_delta.is_empty()
                && let Some(cb) = &self.config.on_stream
            {
                let mut tr_evt = serde_json::json!({
                    "kind": "delta",
                    "id": id,
                    "text": trailing_delta,
                });
                if let Some(sid) = &m.session_id {
                    tr_evt["session_id"] = serde_json::json!(sid);
                }
                cb(tr_evt);
            }
            m.pending_approval = None;
            m.status = match &result.reply {
                ContextModelReply::Answer(_) | ContextModelReply::WorkAnswer { .. } => "answered",
                ContextModelReply::Clarification(_) => "clarification",
                ContextModelReply::Stopped => "stopped",
            }
            .into();
            let mut final_reply = result.reply;
            if let ContextModelReply::WorkAnswer {
                markdown,
                tool_steps,
            } = &final_reply
            {
                if !tool_steps.is_empty() {
                    m.tool_steps = tool_steps.clone();
                }
                let (clean_markdown, extracted_followups) =
                    crate::chat_followups::extract_and_strip_followups(markdown);
                let used_sources: Vec<String> = citations
                    .iter()
                    .filter(|c| c.id.starts_with('S') && c.source_kind.as_deref() != Some("context"))
                    .map(|c| c.id.clone())
                    .collect();
                let source_index: Vec<SourceLabel> = citations
                    .iter()
                    .filter(|c| c.id.starts_with('S') && c.source_kind.as_deref() != Some("context"))
                    .map(|c| SourceLabel {
                        id: c.id.clone(),
                        label: c.label.clone(),
                    })
                    .collect();
                let ast = ReportAst {
                    schema_version: 1,
                    title: "工作回复".into(),
                    blocks: vec![ReportBlock::Paragraph {
                        text: clean_markdown.clone(),
                        sources: used_sources,
                    }],
                    source_index,
                };
                m.markdown = Some(clean_markdown);
                m.followups = extracted_followups;
                let rejected_count = m
                    .tool_steps
                    .iter()
                    .filter(|s| s.status == "rejected")
                    .count();
                m.detail = if m.tool_steps.is_empty() {
                    "已结合获准背景返回回答。".into()
                } else if rejected_count == m.tool_steps.len() {
                    "已拒绝执行请求的操作。".into()
                } else if rejected_count > 0 {
                    format!(
                        "已完成 {} 项操作，已拒绝 {} 项操作。",
                        m.tool_steps.len() - rejected_count,
                        rejected_count
                    )
                } else {
                    format!("已完成 {} 项工作操作并生成回复。", m.tool_steps.len())
                };
                m.reply = Some(ContextModelReply::Answer(BackendDraft {
                    ast,
                    input_package: run,
                    uncertainty: vec![],
                }));
            } else {
                if let ContextModelReply::Answer(draft) = &mut final_reply {
                    m.followups =
                        crate::chat_followups::strip_followups_from_report_ast(&mut draft.ast);
                } else {
                    m.followups.clear();
                }
                m.detail = match &final_reply {
                    ContextModelReply::Clarification(q) => q.clone(),
                    ContextModelReply::Stopped => "本次回答已停止。".into(),
                    _ => "仅回答问题，未创建工作任务或保存产物。".into(),
                };
                m.reply = Some(final_reply);
            }
            m.citations = citations;
            if let Some(cb) = &self.config.on_stream {
                let mut done_evt = serde_json::json!({
                    "kind": "done",
                    "id": id,
                    "state": m.status,
                });
                if let Some(sid) = &m.session_id {
                    done_evt["session_id"] = serde_json::json!(sid);
                }
                if !m.followups.is_empty() {
                    done_evt["followups"] = serde_json::json!(m.followups);
                }
                if !m.cross_modal_evidence.is_empty() {
                    done_evt["cross_modal_evidence"] = serde_json::json!(m.cross_modal_evidence);
                }
                if !m.cross_modal_links.is_empty() {
                    done_evt["cross_modal_links"] = serde_json::json!(m.cross_modal_links);
                }
                if !m.decision_evolutions.is_empty() {
                    done_evt["decision_evolutions"] = serde_json::json!(m.decision_evolutions);
                }
                if !m.open_commitments.is_empty() {
                    done_evt["open_commitments"] = serde_json::json!(m.open_commitments);
                }
                cb(done_evt);
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.finish_error(id, attempt, &e.message);
        }
    }
    fn finish_error(&self, id: RunId, attempt: JobId, detail: &str) {
        self.finish_error_detailed(id, attempt, detail, None, None);
    }
    fn finish_error_detailed(
        &self,
        id: RunId,
        attempt: JobId,
        detail: &str,
        error_code: Option<String>,
        error_detail: Option<String>,
    ) {
        let mut emit_evt: Option<serde_json::Value> = None;
        if let Ok(mut all) = self.messages.lock()
            && let Some(m) = all.get_mut(&id)
            && m.attempt == attempt
            && !m.closed
        {
            m.clear_response();
            m.status = "failed".into();
            m.detail = detail.into();
            m.error_code = error_code;
            m.error_detail = error_detail;
            if self.config.on_stream.is_some() {
                let mut evt = serde_json::json!({
                    "kind": "error",
                    "id": id,
                    "state": "failed",
                    "detail": m.detail,
                });
                if let Some(sid) = &m.session_id {
                    evt["session_id"] = serde_json::json!(sid);
                }
                if let Some(ec) = &m.error_code {
                    evt["error_code"] = serde_json::json!(ec);
                }
                if let Some(ed) = &m.error_detail {
                    evt["error_detail"] = serde_json::json!(ed);
                }
                emit_evt = Some(evt);
            }
        }
        if let (Some(cb), Some(evt)) = (&self.config.on_stream, emit_evt) {
            cb(evt);
        }
    }
    fn finish_worker(&self, id: RunId, attempt: JobId) {
        let cleanup = self.messages.lock().ok().and_then(|mut all| {
            all.get_mut(&id).and_then(|m| {
                if m.attempt != attempt {
                    return None;
                }
                m.working = false;
                if let Some(notice) = &m.notice {
                    use memoweave_notifications::{Action, State};
                    let state = if m.closed || m.cancel.load(Ordering::Acquire) || !self.current(m)
                    {
                        State::Cancelled
                    } else {
                        match m.status.as_str() {
                            "answered" => State::Completed,
                            "clarification" => State::WaitingInput,
                            "stopped" => State::Cancelled,
                            _ => State::Failed,
                        }
                    };
                    let action = if state == State::Failed {
                        Action::OpenSettings
                    } else {
                        Action::OpenConversation
                    };
                    let _ = notice.report(state, Some(action));
                }
                if m.closed { Some(m.run) } else { None }
            })
        });
        if let Some(run) = cleanup {
            self.cleanup(id, run);
        }
    }
    fn cleanup(&self, id: RunId, run: RunId) {
        let complete = (self.config.end_run)(run).is_ok();
        if let Ok(mut all) = self.messages.lock() {
            if complete {
                all.remove(&id);
            } else if let Some(m) = all.get_mut(&id) {
                m.cleanup_pending = true;
            }
        }
    }
    pub fn read(&self, id: RunId) -> Result<DesktopView, UiError> {
        let mut all = self.messages.lock().map_err(|_| stale())?;
        let m = all.get_mut(&id).ok_or_else(stale)?;
        if !self.current(m)
            || (m.working
                && m.status != "awaiting_approval"
                && m.handle
                    .as_ref()
                    .is_some_and(|h| self.builder.check(h).is_err()))
        {
            m.cancel.store(true, Ordering::Release);
            m.approval_signal.1.notify_all();
            m.clear_response();
            m.detail.zeroize();
            drop(all);
            self.close(id)?;
            return Err(stale());
        }
        let answer = match &m.reply {
            Some(ContextModelReply::Answer(draft)) => {
                Some(serde_json::to_value(&draft.ast).map_err(|_| stale())?)
            }
            _ => None,
        };
        let evidence_count = m
            .citations
            .iter()
            .filter(|c| {
                c.id.starts_with('S')
                    && c.source_kind.as_deref() != Some("context")
                    && c.label != "本轮对话上下文"
            })
            .count();
        Ok(DesktopView::ChatMessage {
            message: ChatMessage {
                id,
                state: m.status.clone(),
                detail: m.detail.clone(),
                error_code: m.error_code.clone(),
                error_detail: m.error_detail.clone(),
                answer,
                markdown: m.markdown.clone(),
                thinking_summary: m.thinking_summary.clone(),
                execution_mode: Some(m.execution_mode),
                tool_steps: m.tool_steps.clone(),
                pending_approval: m.pending_approval.clone(),
                citations: m.citations.clone(),
                cross_modal_evidence: m.cross_modal_evidence.clone(),
                cross_modal_links: m.cross_modal_links.clone(),
                decision_evolutions: m.decision_evolutions.clone(),
                open_commitments: m.open_commitments.clone(),
                followups: m.followups.clone(),
                query_revision: m.query_revision,
                can_adjust: !m.working && m.request.is_some(),
                scope_label: match m.project {
                    Some(id) => self.builder.project_label(id).map_err(|_| stale())?,
                    None if m
                        .request
                        .as_ref()
                        .is_some_and(|r| r.query.lexical.query.use_scope == UseScope::LongTerm) =>
                    {
                        if m.working {
                            "已连接本机工作记忆".into()
                        } else if evidence_count > 0 {
                            format!("已关联工作记忆（{evidence_count} 条依据）")
                        } else {
                            "已连接本机工作记忆".into()
                        }
                    }
                    None => "仅发送问题（未授权读取记忆库）".into(),
                },
            },
        })
    }
    pub fn decide_approval(
        &self,
        id: RunId,
        request_id: &str,
        approve: bool,
    ) -> Result<DesktopView, UiError> {
        let signal = {
            let mut all = self.messages.lock().map_err(|_| stale())?;
            let m = all.get_mut(&id).ok_or_else(stale)?;
            if !self.current(m) {
                return Err(stale());
            }
            let Some(pending) = &m.pending_approval else {
                return Err(error("no_pending_approval", "当前没有待确认的操作请求。"));
            };
            if pending.request_id != request_id {
                return Err(error("approval_mismatch", "审批请求已变化，请刷新查看最新状态。"));
            }
            m.approval_signal.clone()
        };
        if let Ok(mut slot) = signal.0.lock() {
            *slot = Some((request_id.to_owned(), approve));
            signal.1.notify_all();
        }
        self.read(id)
    }
    pub fn close(&self, id: RunId) -> Result<DesktopView, UiError> {
        let cleanup = {
            let mut all = self.messages.lock().map_err(|_| stale())?;
            let Some(m) = all.get_mut(&id) else {
                return Ok(DesktopView::ChatClosed {
                    id,
                    cleanup_pending: false,
                });
            };
            m.closed = true;
            if let Some(notice) = &m.notice {
                use memoweave_notifications::{Action, State};
                let _ = notice.report(
                    if m.working {
                        State::Cancelling
                    } else {
                        State::Cancelled
                    },
                    Some(Action::OpenConversation),
                );
            }
            m.cancel.store(true, Ordering::Release);
            m.approval_signal.1.notify_all();
            m.clear_response();
            m.detail.zeroize();
            (m.run, m.working, m.session_id.clone())
        };
        if cleanup.1
            && let Some(cb) = &self.config.on_stream
        {
            let mut stop_evt = serde_json::json!({
                "kind": "done",
                "id": id,
                "state": "stopped",
            });
            if let Some(sid) = &cleanup.2 {
                stop_evt["session_id"] = serde_json::json!(sid);
            }
            cb(stop_evt);
        }
        // No provider deletion receipt is claimed while a worker is active.
        // LIF's deny gate changes before waiting for that worker to finish.
        (self.config.invalidate_run)(cleanup.0)?;
        if !cleanup.1 {
            self.cleanup(id, cleanup.0);
        }
        let pending = self.messages.lock().map_err(|_| stale())?.contains_key(&id);
        Ok(DesktopView::ChatClosed {
            id,
            cleanup_pending: pending,
        })
    }
    /// Call on Root policy/deletion/foreground changes. Reads also revalidate;
    /// this eager path cancels work even when the UI is not polling.
    pub fn invalidate_all(&self) -> Result<(), UiError> {
        let ids = self
            .messages
            .lock()
            .map_err(|_| stale())?
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for id in ids {
            self.close(id)?;
        }
        Ok(())
    }
    /// Root's periodic cleanup invokes this even when no view is open.
    pub fn sweep(&self) -> Result<usize, UiError> {
        let expired = self
            .messages
            .lock()
            .map_err(|_| stale())?
            .iter()
            .filter(|(_, m)| {
                !self.current(m)
                    || (m.working
                        && m.status != "awaiting_approval"
                        && m.handle
                            .as_ref()
                            .is_some_and(|h| self.builder.check(h).is_err()))
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in &expired {
            self.close(*id)?;
        }
        Ok(expired.len())
    }
}
impl Drop for RootChatService {
    fn drop(&mut self) {
        if let Ok(all) = self.messages.get_mut() {
            for m in all.values() {
                m.cancel.store(true, Ordering::Release);
                m.approval_signal.1.notify_all();
                let _ = (self.config.end_run)(m.run);
            }
        }
    }
}
pub struct ChatDesktopAdapter {
    pub inner: Arc<dyn DesktopCore>,
    pub chat: Arc<RootChatService>,
}
impl DesktopCore for ChatDesktopAdapter {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        match &request.action {
            DesktopAction::ChatSend { text, event_refs } => {
                self.chat.send(request.request_id, text, event_refs)
            }
            DesktopAction::ChatSendWithInputs {
                text,
                event_refs,
                input_ids,
            } => self
                .chat
                .send_with_inputs(request.request_id, text, event_refs, input_ids),
            DesktopAction::ChatSendWithHistory {
                text,
                event_refs,
                input_ids,
                history,
                session_id,
            } => self.chat.send_with_inputs_history_and_session(
                request.request_id,
                text,
                event_refs,
                input_ids,
                history,
                session_id.as_deref(),
            ),
            DesktopAction::ChatRead { id } => self.chat.read(*id),
            DesktopAction::ChatClose { id } => self.chat.close(*id),
            DesktopAction::ChatRequery {
                id,
                expected_revision,
                project,
            } => self.chat.requery(*id, *expected_revision, *project),
            DesktopAction::GetStatus {} => {
                let mut view = self.inner.handle(request)?;
                if let DesktopView::Status { status } = &mut view {
                    status.chat_ready = self.chat.ready();
                    if status.chat_ready {
                        status.detail = "可浏览获准记录，并就相关工作只读提问。".into();
                    }
                }
                Ok(view)
            }
            _ => self.inner.handle(request),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r40_egress_budget_error_guides_user_to_budget_settings() {
        let (msg, code, _detail) = format_send_failure(
            RunId::new(),
            JobId::new(),
            ContextCallFailure {
                error: memoweave_model_gateway::egress::EgressError::Budget,
                code: None,
                detail: None,
                confirmed_not_sent: true,
                warm_reused: false,
            },
        );
        assert_eq!(code.as_deref(), Some("egress_budget"));
        assert!(msg.contains("设置 → 模型与对话 → 外部代理"), "msg={msg}");
        assert!(msg.contains("不限额度"), "msg={msg}");
        assert!(msg.contains("清零计数"), "msg={msg}");
        assert!(!msg.contains("egress_budget"), "must not leak raw code: {msg}");

        // Regression (#465 P2): internal driver codes like sandbox_not_confirmed must NEVER leak
        // raw snake_case identifiers into user-facing Chinese Chat error bubbles.
        let (sb_msg, sb_code, sb_detail) = format_send_failure(
            RunId::new(),
            JobId::new(),
            ContextCallFailure {
                error: memoweave_model_gateway::egress::EgressError::UnknownOutcome,
                code: Some("sandbox_not_confirmed".into()),
                detail: Some("sandbox mismatch".into()),
                confirmed_not_sent: true,
                warm_reused: false,
            },
        );
        assert_eq!(sb_code.as_deref(), Some("sandbox_not_confirmed"));
        assert_eq!(sb_detail.as_deref(), Some("sandbox mismatch"));
        assert!(sb_msg.contains("隔离策略"), "sb_msg={sb_msg}");
        assert!(!sb_msg.contains("sandbox_not_confirmed"), "leaked code: {sb_msg}");
        assert!(!sb_msg.contains("sandbox mismatch"), "leaked raw detail: {sb_msg}");
    }

    #[test]
    fn r70_multiturn_kb_query_resolves_assistant_coref_and_avoids_topic_switch_pollution() {
        let history = vec![ChatHistoryTurn {
            question: "星桥项目谁负责？".into(),
            answer: "星桥迁移方案由何志远负责回滚演练。".into(),
        }];
        let q1 = build_multiturn_kb_query("他还有哪些任务？", &history);
        assert!(q1.contains("何志远"), "must extract entity from prior assistant answer: {q1}");

        let hist_date = vec![ChatHistoryTurn {
            question: "2026年3月做了什么？".into(),
            answer: "完成了旧版结算系统调研。".into(),
        }];
        let q2 = build_multiturn_kb_query("启明零信任网关供应商是谁？", &hist_date);
        assert_eq!(q2, "启明零信任网关供应商是谁？", "self-contained topic switch must stay clean");
    }

    #[test]
    fn r71_chat_maps_subgraph_insights_and_enriches_citations() {
        let sub = crate::kb_context::KbContextSubgraph {
            nodes: vec![],
            edges: vec![],
            cross_modal_evidence: vec![crate::kb_context::CrossModalEvidenceItem {
                id: "timeline:1".into(),
                modality: "voice".into(),
                title: "极星网关评审会".into(),
                excerpt: "确认采用 Rust 数据面".into(),
                occurred_date: Some("2026-12-24".into()),
                occurred_time: Some("14:30".into()),
                occurred_ms: Some(1_798_093_800_000),
                source_label: "会议录音".into(),
                citation_tag: "[语音 · 2026-12-24 14:30]".into(),
                linked_node_ids: vec!["d9-polaris".into()],
                correlation_reasons: vec!["同项目关联".into()],
                relevance_score: 0.92,
            }],
            cross_modal_links: vec![crate::kb_context::CrossModalLink {
                modality_a: "voice".into(),
                item_a_id: "timeline:1".into(),
                modality_b: "screen".into(),
                item_b_id: "screen:2".into(),
                reason: "同工作时段跨模态关联（相差5分钟）".into(),
                time_delta_minutes: Some(5),
            }],
            decision_evolutions: vec![crate::kb_context::DecisionEvolution {
                subject: "风行数据总线".into(),
                dimension: "方案选型".into(),
                status: "superseded".into(),
                previous: crate::kb_context::intel::DecisionSnapshot {
                    id: "old".into(),
                    title: "初版方案".into(),
                    date: Some("2026-03-10".into()),
                    modality: "document".into(),
                    value: "MySQL".into(),
                    excerpt: "初期定为 MySQL".into(),
                },
                latest: crate::kb_context::intel::DecisionSnapshot {
                    id: "new".into(),
                    title: "最新决议".into(),
                    date: Some("2026-12-20".into()),
                    modality: "voice".into(),
                    value: "PostgreSQL".into(),
                    excerpt: "改为 PostgreSQL".into(),
                },
                summary: "风行数据总线由 MySQL 改为 PostgreSQL".into(),
            }],
            open_commitments: vec![crate::kb_context::OpenCommitment {
                id: "commit:1".into(),
                text: "周五前提交回滚清单".into(),
                owner: Some("何志远".into()),
                due_hint: Some("周五前".into()),
                subject: Some("极星网关".into()),
                source_id: "timeline:1".into(),
                source_label: "会议录音".into(),
                modality: "voice".into(),
                occurred_date: Some("2026-12-24".into()),
                evidence_quote: "何志远承诺周五前提交回滚清单".into(),
                confidence: 0.91,
            }],
            workstreams: vec![],
            weave_insights: vec![],
        };

        let (ev, links, evos, commits) = map_subgraph_insights(Some(&sub));
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].citation_tag, "[语音 · 2026-12-24 14:30]");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].time_delta_minutes, Some(5));
        assert_eq!(evos.len(), 1);
        assert_eq!(evos[0].status, "superseded");
        assert_eq!(evos[0].latest.value, "PostgreSQL");
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].owner.as_deref(), Some("何志远"));

        // Verify JSON contract matches apps/windows/src/bridge/chat.ts field names
        let msg = ChatMessage {
            id: RunId::new(),
            state: "answered".into(),
            detail: "ok".into(),
            error_code: None,
            error_detail: None,
            answer: None,
            markdown: Some("已汇总。".into()),
            execution_mode: Some(CodexExecutionMode::ReadOnly),
            tool_steps: vec![],
            pending_approval: None,
            thinking_summary: None,
            citations: vec![ChatCitation {
                id: "S1".into(),
                label: "极星网关评审会".into(),
                text: "确认采用 Rust 数据面".into(),
                truncated: false,
                source_kind: Some("imported_audio".into()),
                modality: Some(source_kind_modality(&SourceKind::ImportedAudio).into()),
                occurred_date: Some("2026-12-24".into()),
                occurred_time: Some("14:30".into()),
                occurred_at: Some("2026-12-24 14:30".into()),
                citation_tag: Some("[语音 · 2026-12-24 14:30]".into()),
                correlation_reasons: vec!["同项目关联".into()],
            }],
            cross_modal_evidence: ev,
            cross_modal_links: links,
            decision_evolutions: evos,
            open_commitments: commits,
            followups: vec!["核对极星网关灰度回滚步骤".into()],
            query_revision: 1,
            can_adjust: true,
            scope_label: "已连接本机工作记忆".into(),
        };
        let val = serde_json::to_value(&msg).unwrap();
        assert_eq!(val["citations"][0]["modality"], "voice");
        assert_eq!(val["citations"][0]["citation_tag"], "[语音 · 2026-12-24 14:30]");
        assert_eq!(val["followups"][0], "核对极星网关灰度回滚步骤");

        // Verify ReportAst follow-up stripping cleans paragraph text and returns followups
        let mut ast = ReportAst {
            schema_version: 1,
            title: "项目汇总".into(),
            blocks: vec![ReportBlock::Paragraph {
                text: "极星网关已进入灰度阶段。\n<!-- memoweave-followups: [\"核对极星网关灰度监控告警\", \"确认全量发布审批人\"] -->".into(),
                sources: vec![],
            }],
            source_index: vec![],
        };
        let extracted = crate::chat_followups::strip_followups_from_report_ast(&mut ast);
        assert_eq!(
            extracted,
            vec!["核对极星网关灰度监控告警", "确认全量发布审批人"]
        );
        if let ReportBlock::Paragraph { text, .. } = &ast.blocks[0] {
            assert_eq!(text, "极星网关已进入灰度阶段。");
        } else {
            panic!("expected paragraph");
        }
        assert_eq!(val["cross_modal_evidence"][0]["modality"], "voice");
        assert_eq!(val["cross_modal_links"][0]["modality_b"], "screen");
        assert_eq!(val["decision_evolutions"][0]["latest"]["value"], "PostgreSQL");
        assert_eq!(val["open_commitments"][0]["owner"], "何志远");
        assert_eq!(source_kind_modality(&SourceKind::Screen), "screen");
        assert_eq!(source_kind_modality(&SourceKind::ImportedDocument), "document");
    }

    #[test]
    fn r71_chat_bookmark_egress_fails_closed_on_unparseable_source_and_deleted_or_denied_timeline() {
        let dir = tempfile::tempdir().unwrap();
        let profile = crate::profile::LocalProfile::open(dir.path()).unwrap();
        let sources = SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        );
        let kb = crate::kb_store::KbStore::new(profile.clone()).unwrap();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(memoweave_policy::Grant {
            id: GrantId::new(),
            permission: memoweave_policy::Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "chat-bm-test")
            .unwrap();
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        let now_mark = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let unavailable = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let seed_source = |res_id: &str, name: &str| -> SourceRef {
            let sr = SourceRef {
                device_id: profile.identity().device,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            let rec = SourceRecord {
                schema_version: 1,
                source: sr.clone(),
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                kind: SourceKind::ImportedDocument,
                resource: Resource {
                    channel: Channel::File,
                    id: res_id.into(),
                },
                display_name: name.into(),
                mime_type: "text/markdown".into(),
                content_sha256: format!("{:x}", Sha256::digest(name.as_bytes())),
                content_bytes: name.len() as u64,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known {
                        at: now_mark.clone(),
                    },
                    captured_at: now_mark.clone(),
                    received_at: now_mark.clone(),
                    recorded_at: now_mark.clone(),
                    valid: None,
                    monotonic: None,
                },
                provenance: None,
                purpose: ImportPurpose::Background,
                use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: Availability::Available,
                    excerpt: unavailable.clone(),
                    transcript: unavailable.clone(),
                    image: unavailable.clone(),
                },
                processing: ProcessingState::Received,
                lifecycle: SourceLifecycle::Active,
                epochs: epochs.clone(),
            };
            sources.accept(rec, name.as_bytes()).unwrap();
            sr
        };

        let ref_ok = seed_source("pub-audio", "公开会议.wav");
        let ref_deny = seed_source("secret-audio", "机密会议.wav");
        let now_ms = chrono::Utc::now().timestamp_millis();

        let mk_tl = |id: EntityId, sr: Option<SourceRef>, deleted: bool| {
            crate::kb_store::StoredTimelineEntry {
                id,
                entry_type: "voice".into(),
                source_type: "audio".into(),
                title: "会议记录".into(),
                body: "会议正文".into(),
                occurred_date: "2026-12-24".into(),
                occurred_time: "10:00".into(),
                occurred_ms: now_ms,
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
                source_ref: sr,
                extra_source_refs: vec![],
                source_label: Some("录音".into()),
                dedupe_key: None,
                created_ms: now_ms,
                updated_ms: now_ms,
                deleted,
            }
        };

        let tl_deleted = EntityId::new();
        kb.upsert_timeline_entry(&mk_tl(tl_deleted, Some(ref_ok.clone()), true))
            .unwrap();
        let tl_denied = EntityId::new();
        kb.upsert_timeline_entry(&mk_tl(tl_denied, Some(ref_deny.clone()), false))
            .unwrap();
        let tl_old_ok = EntityId::new();
        kb.upsert_timeline_entry(&mk_tl(tl_old_ok, Some(ref_ok.clone()), false))
            .unwrap();

        let permit_rec = |rec: &SourceRecord| rec.resource.id != "secret-audio";
        let allow_tl = |entry: &crate::kb_store::StoredTimelineEntry| {
            entry.source_ref.iter().all(|r| {
                sources
                    .current(r, &UseScope::LongTerm)
                    .ok()
                    .is_some_and(|rec| permit_rec(&rec))
            })
        };
        let empty_allowed = std::collections::BTreeSet::new();

        // 1. Unparseable non-empty source_id MUST fail closed
        assert!(
            !chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                Some("unparseable-source-key"),
                None,
                &empty_allowed,
            ),
            "unparseable source_id must fail closed"
        );
        // 2. Denied SourceRef source_id MUST fail closed
        let deny_key = ref_deny.idempotency_key();
        assert!(
            !chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                Some(&deny_key),
                None,
                &empty_allowed,
            ),
            "policy-denied source_id must fail closed"
        );
        // 3. Bookmark on a deleted timeline entry (source_id=None) MUST fail closed
        let del_tid = tl_deleted.to_string();
        assert!(
            !chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                None,
                Some(&del_tid),
                &empty_allowed,
            ),
            "bookmark on deleted timeline entry must fail closed"
        );
        // 4. Bookmark on an out-of-window policy-denied timeline entry MUST fail closed
        let deny_tid = tl_denied.to_string();
        assert!(
            !chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                None,
                Some(&deny_tid),
                &empty_allowed,
            ),
            "bookmark on policy-denied out-of-window timeline entry must fail closed"
        );
        // 5. Bookmark on an unparseable/pending timeline_entry_id MUST fail closed
        assert!(
            !chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                None,
                Some("mobile-bm-pending:12345"),
                &empty_allowed,
            ),
            "unparseable pending timeline_entry_id must fail closed"
        );
        // 6. Bookmark on an older non-deleted permitted timeline entry remains allowed
        let ok_tid = tl_old_ok.to_string();
        assert!(
            chat_bookmark_permitted(
                &kb,
                &sources,
                &permit_rec,
                &allow_tl,
                None,
                Some(&ok_tid),
                &empty_allowed,
            ),
            "older non-deleted permitted timeline entry should remain accessible"
        );
    }
}
