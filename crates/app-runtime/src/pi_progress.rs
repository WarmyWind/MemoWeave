//! Display-only native tool lifecycle; no arguments, result bodies or authority.
use memoweave_agent_host::ToolError;
use memoweave_desktop::*;
use memoweave_domain::RunId;

pub(crate) fn started(turn: &mut BuiltinTurn, id: RunId, name: &str, query: Option<&str>) {
    let tool = match name {
        "memory_search" => BuiltinToolKind::MemorySearch,
        "find_confirmed_methods" => BuiltinToolKind::FindConfirmedMethods,
        "select_preparation_task" => BuiltinToolKind::SelectPreparationTask,
        "read_memory_source" | "resolve_memory_time" => BuiltinToolKind::ReadMemorySource,
        "list_session_documents" => BuiltinToolKind::ListSessionDocuments,
        "read_session_document" => BuiltinToolKind::ReadSessionDocument,
        "read_selected_window" => BuiltinToolKind::ReadSelectedWindow,
        "observe_window_controls" => BuiltinToolKind::ObserveWindowControls,
        "act_on_window_control" => BuiltinToolKind::ActOnWindowControl,
        "write_markdown" => BuiltinToolKind::WriteMarkdown,
        "write_docx" => BuiltinToolKind::WriteDocx,
        "list_agent_skills" => BuiltinToolKind::ListAgentSkills,
        "read_agent_skill" => BuiltinToolKind::ReadAgentSkill,
        _ => BuiltinToolKind::Unknown,
    };
    let clean_query = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>());
    let initial_summary = (tool == BuiltinToolKind::MemorySearch)
        .then(|| {
            clean_query
                .as_deref()
                .map(|q| format!("查询工作记忆：“{q}”"))
        })
        .flatten();
    if turn.steps.len() < 64 && !turn.steps.iter().any(|s| s.id == id) {
        turn.steps.push(BuiltinToolStep {
            id,
            tool,
            state: BuiltinStepState::Running,
            failure: None,
            method: None,
            query: clean_query,
            hit_count: None,
            summary: initial_summary,
        });
        turn.tool_calls = turn.steps.len() as u32;
    }
}
pub(crate) fn waiting(turn: &mut BuiltinTurn) {
    if let Some(s) = turn.steps.last_mut()
        && s.state == BuiltinStepState::Running
    {
        s.state = BuiltinStepState::WaitingApproval;
    }
}
pub(crate) fn completed(turn: &mut BuiltinTurn, id: RunId, result: &serde_json::Value) {
    if let Some(s) = turn.steps.iter_mut().find(|s| s.id == id) {
        s.state = BuiltinStepState::Completed;
        s.failure = None;
        if s.tool == BuiltinToolKind::MemorySearch {
            let hits = result["hits"].as_array().map_or(0, Vec::len);
            let kb_nodes = result["context"]["kb_nodes"].as_array().map_or(0, Vec::len);
            let total = (hits + kb_nodes).min(u32::MAX as usize) as u32;
            s.hit_count = Some(total);
            s.summary = Some(match s.query.as_deref() {
                Some(q) => format!("查询工作记忆：“{q}” · 命中 {total} 条"),
                None => format!("查询工作记忆 · 命中 {total} 条"),
            });
        }
        if s.tool == BuiltinToolKind::ReadAgentSkill {
            s.method = match result["name"].as_str() {
                Some("memory-review") => Some("工作记忆核对"),
                Some("document-check") => Some("会话资料核对"),
                Some("file-draft") => Some("文件初稿"),
                Some("work-brief") => Some("工作说明与初稿"),
                Some("browser-check") => Some("浏览器与窗口核对"),
                _ => None,
            }
            .map(str::to_owned);
        }
    }
}
pub(crate) fn failed(turn: &mut BuiltinTurn, id: RunId, reason: ToolError) {
    if let Some(s) = turn.steps.iter_mut().find(|s| s.id == id) {
        s.state = BuiltinStepState::Failed;
        s.failure = Some(match reason {
            ToolError::Denied => BuiltinStepFailure::Denied,
            ToolError::Invalid => BuiltinStepFailure::Invalid,
            ToolError::Unavailable => BuiltinStepFailure::Unavailable,
            ToolError::Stale => BuiltinStepFailure::Stale,
            ToolError::NotApproved => BuiltinStepFailure::NotApproved,
        });
    }
}
pub(crate) fn settle(turn: &mut BuiltinTurn, cancelled: bool) {
    for s in &mut turn.steps {
        if matches!(
            s.state,
            BuiltinStepState::Running | BuiltinStepState::WaitingApproval
        ) {
            s.state = if cancelled {
                BuiltinStepState::Cancelled
            } else {
                BuiltinStepState::Failed
            };
            s.failure = (!cancelled).then_some(BuiltinStepFailure::Interrupted);
        }
    }
}
