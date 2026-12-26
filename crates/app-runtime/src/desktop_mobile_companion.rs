//! Authenticated LAN mobile companion bridge: live chat relay, cross-device
//! draft handoff into Desktop chat sessions, and full Desktop task snapshot.
use super::*;
use memoweave_sync::{
    mobile_chat::{MobileChatSessionSummary, MobileDraftItem, MobileTaskItem},
    mobile_kb::{
        MAX_MOBILE_ACTIVE_DATES, MAX_MOBILE_KB_EDGES, MAX_MOBILE_KB_NODES, MAX_MOBILE_KB_TIMELINE,
        MobileKbEdge, MobileKbNode, MobileKbSnapshotData, MobileTimelineItem,
    },
    primary_session::MobileCompanionProvider,
    transfers::TransferError,
};
use std::time::{Duration, Instant};

struct RootMobileCompanion {
    root: Weak<DesktopRoot>,
}

pub(super) fn provider(root: Weak<DesktopRoot>) -> Arc<dyn MobileCompanionProvider> {
    Arc::new(RootMobileCompanion { root })
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

fn extract_digits(text: &str) -> Option<u32> {
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn extract_name_after(text: &str, markers: &[&str]) -> Option<String> {
    for marker in markers {
        if let Some(idx) = text.find(marker) {
            let tail = text[idx + marker.len()..].trim();
            let cleaned = tail
                .trim_matches(|c: char| {
                    matches!(c, '“' | '”' | '"' | '\'' | '「' | '」' | '。' | '！' | '，' | ' ')
                })
                .trim();
            if !cleaned.is_empty() && cleaned.chars().count() <= 32 {
                return Some(cleaned.to_owned());
            }
        }
    }
    None
}

fn render_ast_answer(answer: &serde_json::Value) -> String {
    let mut parts = Vec::new();
    if let Some(title) = answer.get("title").and_then(|v| v.as_str())
        && !title.trim().is_empty()
    {
        parts.push(format!("### {title}"));
    }
    if let Some(blocks) = answer.get("blocks").and_then(|v| v.as_array()) {
        for block in blocks {
            match block.get("kind").and_then(|v| v.as_str()).unwrap_or("") {
                "heading" => {
                    if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                        parts.push(format!("### {text}"));
                    }
                }
                "paragraph" => {
                    if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                        parts.push(text.to_owned());
                    }
                }
                "list" => {
                    if let Some(items) = block.get("items").and_then(|v| v.as_array()) {
                        let lines = items
                            .iter()
                            .filter_map(|v| v.as_str())
                            .map(|s| format!("- {s}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        if !lines.is_empty() {
                            parts.push(lines);
                        }
                    }
                }
                "table" => {
                    if let Some(headers) = block.get("headers").and_then(|v| v.as_array()) {
                        let header_line = headers
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(" | ");
                        let mut lines = vec![header_line];
                        if let Some(rows) = block.get("rows").and_then(|v| v.as_array()) {
                            for row in rows {
                                if let Some(cols) = row.as_array() {
                                    lines.push(
                                        cols.iter()
                                            .filter_map(|v| v.as_str())
                                            .collect::<Vec<_>>()
                                            .join(" | "),
                                    );
                                }
                            }
                        }
                        parts.push(lines.join("\n"));
                    }
                }
                _ => {}
            }
        }
    }
    parts.join("\n\n")
}

impl RootMobileCompanion {
    fn upgrade(&self) -> Result<Arc<DesktopRoot>, TransferError> {
        self.root.upgrade().ok_or(TransferError::Denied)
    }

    fn mutations_blocked(root: &DesktopRoot) -> bool {
        root.controls.blocked() || root.startup_cleanup_pending()
    }

    fn memory_persist_allowed(root: &DesktopRoot) -> bool {
        root.profile.memory_allowed(Stage::Persist)
    }

    fn memory_display_allowed(root: &DesktopRoot) -> bool {
        root.profile.memory_allowed(Stage::QueryDisplay)
    }

    fn blocked_mutation_reply(root: &DesktopRoot) -> (String, String, Option<String>) {
        let msg = if root.controls.blocked() {
            "电脑端当前处于「紧急停止」状态，暂不执行远程修改或新工作操作。请在电脑端界面本地确认并恢复后再试。".into()
        } else {
            "电脑端本机资料正在恢复清理，暂不执行远程修改操作，请稍后再试。".into()
        };
        (msg, "织记桌面控制".into(), Some("已阻止远程变更".into()))
    }

    fn try_desktop_control(
        &self,
        root: &DesktopRoot,
        message: &str,
    ) -> Option<(String, String, Option<String>)> {
        let trimmed = message.trim();
        let lower = trimmed.to_ascii_lowercase();

        // 1. Emergency stop (highest priority, never delegated to shell/LLM)
        if trimmed.contains("紧急停止")
            || trimmed.contains("立即停止全部采集")
            || trimmed.contains("停止全部采集")
            || lower.contains("emergency stop")
        {
            return match root.emergency_stop() {
                Ok(_) => {
                    root.notify_control_state_changed();
                    Some((
                        "已在电脑端立即触发「紧急停止全部采集」，所有麦克风、窗口 OCR、手机授权与后台任务均已停止。".into(),
                        "织记桌面控制".into(),
                        Some("已执行紧急停止".into()),
                    ))
                }
                Err(err) => Some((
                    format!("尝试执行紧急停止时返回：{}", err.message),
                    "织记桌面控制".into(),
                    Some("紧急停止受阻".into()),
                )),
            };
        }

        // Guard against hijacking pure technical/explanatory questions
        let looks_explanatory = trimmed.chars().count() > 140
            || trimmed.contains('\n')
            || trimmed.contains("```")
            || trimmed.contains("解释")
            || trimmed.contains("原理")
            || trimmed.contains("什么是")
            || trimmed.contains("为什么")
            || trimmed.contains("区别")
            || trimmed.contains("对比")
            || trimmed.contains("如何实现")
            || trimmed.contains("怎么实现")
            || trimmed.contains("不要执行任何命令")
            || trimmed.contains("不要执行命令")
            || lower.contains("prefers-color-scheme")
            || lower.contains("css")
            || lower.contains("html")
            || lower.contains("javascript");
        if looks_explanatory {
            return None;
        }

        // 2. Resume global work (strictly requires Desktop-local confirmation)
        if trimmed.contains("恢复后台") || trimmed.contains("恢复新工作") || trimmed.contains("解除紧急停止") {
            return Some((
                "为保障本机安全，解除紧急停止或恢复后台工作需要在电脑端织记界面中本地确认操作，暂不支持通过手机远程直接解除。".into(),
                "织记桌面控制".into(),
                Some("需在电脑端本地确认".into()),
            ));
        }

        // 3. Pause / Resume all capture
        if trimmed.contains("暂停采集") || trimmed.contains("暂停所有采集") || trimmed.contains("暂停全部采集") {
            if root.startup_cleanup_pending() {
                return Some(Self::blocked_mutation_reply(root));
            }
            return match root.pause_all_capture() {
                Ok(_) => {
                    root.notify_control_state_changed();
                    Some((
                        "已统一暂停电脑端与已授权手机采集。需要继续时请在电脑端界面本地确认恢复采集。".into(),
                        "织记桌面控制".into(),
                        Some("已暂停采集".into()),
                    ))
                }
                Err(err) => Some((
                    format!("暂停采集时返回：{}", err.message),
                    "织记桌面控制".into(),
                    None,
                )),
            };
        }
        if trimmed.contains("恢复采集") {
            return Some((
                "为保障隐私与采集边界，恢复已暂停的采集需要在电脑端织记界面中本地确认操作，暂不支持通过手机远程直接恢复。".into(),
                "织记桌面控制".into(),
                Some("需在电脑端本地确认".into()),
            ));
        }

        // 4. Desktop theme switch
        if (trimmed.contains("电脑") || trimmed.contains("桌面"))
            && (trimmed.contains("深色") || trimmed.contains("暗色") || trimmed.contains("浅色") || trimmed.contains("跟随系统"))
        {
            if Self::mutations_blocked(root) {
                return Some(Self::blocked_mutation_reply(root));
            }
            let (mode, label) = if trimmed.contains("深色") || trimmed.contains("暗色") {
                ("dark", "深色模式")
            } else if trimmed.contains("浅色") {
                ("light", "浅色模式")
            } else {
                ("system", "跟随系统")
            };
            root.emit_mobile_command(serde_json::json!({
                "kind": "set_theme",
                "mode": mode,
            }));
            return Some((
                format!("已将电脑端织记外观切换为「{label}」。"),
                "织记桌面控制".into(),
                Some(format!("电脑外观 -> {label}")),
            ));
        }

        // 5. Proactive VAD on desktop
        if trimmed.contains("主动感知") || lower.contains("proactive vad") || trimmed.contains("自动收音") {
            let disable = trimmed.contains("关闭") || trimmed.contains("停止") || trimmed.contains("禁用");
            let enable = !disable && (trimmed.contains("开启") || trimmed.contains("打开") || trimmed.contains("启用"));
            if enable || disable {
                if Self::mutations_blocked(root) {
                    return Some(Self::blocked_mutation_reply(root));
                }
                let policy = root
                    .profile
                    .policy()
                    .cache_stamp()
                    .map(|s| s.epochs.policy)
                    .unwrap_or(0);
                return match root.audio.set_proactive_audio(enable, None, policy) {
                    Ok(_) => {
                        root.notify_control_state_changed();
                        let state = if enable { "已开启" } else { "已关闭" };
                        Some((
                            format!("电脑端主动感知（VAD 自动收音）{state}。"),
                            "织记桌面控制".into(),
                            Some(format!("电脑主动感知：{state}")),
                        ))
                    }
                    Err(err) => Some((
                        format!("更新电脑端主动感知失败：{}", err.message),
                        "织记桌面控制".into(),
                        None,
                    )),
                };
            }
        }

        // 5b. Inspect local bundled recognition & memory models (5-model local readiness)
        let asks_local_models = trimmed.contains("本机工作记忆")
            || trimmed.contains("工作记忆")
            || trimmed.contains("本地模型")
            || trimmed.contains("本机模型")
            || trimmed.contains("5 项本地模型")
            || trimmed.contains("5项本地模型")
            || trimmed.contains("五项本地模型")
            || trimmed.contains("识别能力")
            || trimmed.contains("识别模型")
            || trimmed.contains("语音模型")
            || trimmed.contains("语音识别")
            || trimmed.contains("声纹")
            || trimmed.contains("语义模型")
            || trimmed.contains("语义检索")
            || trimmed.contains("向量模型")
            || trimmed.contains("嵌入模型")
            || lower.contains("asr")
            || lower.contains("ocr")
            || lower.contains("vad")
            || lower.contains("embedding")
            || ((trimmed.contains("语音") || trimmed.contains("听写") || trimmed.contains("转写"))
                && (trimmed.contains("模型") || trimmed.contains("识别") || trimmed.contains("状态") || trimmed.contains("就绪")));
        let asks_chat_llm = trimmed.contains("对话模型")
            || trimmed.contains("外部代理")
            || trimmed.contains("会话代理")
            || lower.contains("llm")
            || lower.contains("ollama")
            || lower.contains("codex")
            || lower.contains("antigravity")
            || lower.contains("hermes")
            || lower.contains("pi cli")
            || trimmed.contains("内置助手")
            || trimmed.contains("内置对话助手");
        let has_inspect_cue = trimmed.contains("查看")
            || trimmed.contains("检查")
            || trimmed.contains("看看")
            || trimmed.contains("确认")
            || trimmed.contains("状态")
            || trimmed.contains("就绪")
            || trimmed.contains("是否可用")
            || trimmed.contains("正常");
        let has_mutating_cue = trimmed.contains("开启")
            || trimmed.contains("打开")
            || trimmed.contains("启用")
            || trimmed.contains("关闭")
            || trimmed.contains("停用")
            || trimmed.contains("停止")
            || trimmed.contains("暂停")
            || trimmed.contains("重建")
            || trimmed.contains("刷新")
            || trimmed.contains("更新")
            || trimmed.contains("改成")
            || trimmed.contains("改为")
            || trimmed.contains("设为")
            || trimmed.contains("导入");
        if asks_local_models && !asks_chat_llm && has_inspect_cue && !has_mutating_cue {
            let mem = if root.profile.memory_allowed(Stage::QueryDisplay) {
                "已开启（本机加密存储）"
            } else {
                "未开启"
            };
            let audio_state = match root.audio.status() {
                Ok(DesktopView::AudioCaptureStatus { model_state, .. }) if model_state == "ready" => "已就绪".to_owned(),
                Ok(DesktopView::AudioCaptureStatus { model_state, .. }) => model_state,
                _ => "待准备".to_owned(),
            };
            let speaker_state = match root.imports.speech.state() {
                Ok(state) if state == "ready" => "已就绪".to_owned(),
                _ => "已内置按需加载".to_owned(),
            };
            let ocr_state = match root.screen.status() {
                Ok(DesktopView::ScreenCaptureStatus { model_state, .. }) if model_state == "ready" => "已就绪".to_owned(),
                Ok(DesktopView::ScreenCaptureStatus { model_state, .. }) => model_state,
                _ => root
                    .imports
                    .image_text_state()
                    .unwrap_or_else(|_| "待准备".to_owned()),
            };
            let sem_state = match root.semantic.status() {
                Ok(DesktopView::SemanticStatus {
                    model_state,
                    indexed,
                    ..
                }) => {
                    let ready_label = if model_state == "ready" {
                        "已就绪"
                    } else {
                        model_state.as_str()
                    };
                    let idx_label = if indexed { "已建索引" } else { "尚未建索引" };
                    format!("{ready_label} · {idx_label}")
                }
                _ => "待核对".to_owned(),
            };
            return Some((
                format!(
                    "电脑端本机工作记忆与 5 项本地模型状态：\n- 本机工作记忆：{mem}\n- 语音识别与 VAD (ASR/VAD)：{audio_state}\n- 声纹说话人模型 (Speaker)：{speaker_state}\n- 文档与截图文字识别 (OCR)：{ocr_state}\n- 语义检索模型 (Embedding)：{sem_state}"
                ),
                "织记桌面控制".into(),
                Some("已读取 5 项本地模型状态".into()),
            ));
        }

        // 6. Inspect capture / device status
        if trimmed.contains("采集状态") || trimmed.contains("麦克风状态") || trimmed.contains("设备状态") {
            let audio = root
                .audio
                .source_status()
                .map(|s| s.detail)
                .unwrap_or_else(|_| "未知".into());
            let screen = root
                .screen
                .source_status()
                .map(|s| s.detail)
                .unwrap_or_else(|_| "未知".into());
            let phone = root
                .phone_sync
                .source_status()
                .map(|s| s.detail)
                .unwrap_or_else(|_| "未知".into());
            let mem = if root.profile.memory_allowed(Stage::QueryDisplay) {
                "已开启"
            } else {
                "未开启"
            };
            let stopped = if root.controls.blocked() {
                "（当前处于全局紧急停止状态）"
            } else {
                ""
            };
            return Some((
                format!(
                    "电脑端当前状态{stopped}：\n- 工作记忆：{mem}\n- 音频采集：{audio}\n- 窗口采集：{screen}\n- 手机同步：{phone}"
                ),
                "织记桌面控制".into(),
                Some("已读取电脑采集状态".into()),
            ));
        }

        // 7. Todos query
        if trimmed.contains("待办") || trimmed.contains("今天有哪些任务") || trimmed.contains("今日任务") {
            if let Ok((items, hint, owner_ready)) = self.work_tasks_inner(root) {
                if !owner_ready {
                    return Some((
                        hint.unwrap_or_else(|| {
                            "电脑端尚未设置你的称呼。你可以直接对我说「把我的称呼改成xxx」，即可立即启用个人待办筛选。".into()
                        }),
                        "织记待办".into(),
                        Some("需设置称呼".into()),
                    ));
                }
                if items.is_empty() {
                    return Some((
                        hint.unwrap_or_else(|| "当前电脑端暂无待处理的个人待办或候选事项。".into()),
                        "织记待办".into(),
                        Some("0 条待办".into()),
                    ));
                }
                let lines = items
                    .iter()
                    .take(12)
                    .enumerate()
                    .map(|(idx, item)| {
                        let tag = if item.is_candidate { "【待确认】" } else { "" };
                        let due = item
                            .due_display
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|s| format!(" · {s}"))
                            .unwrap_or_default();
                        format!("{}. {}{}{}", idx + 1, tag, item.title, due)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Some((
                    format!("电脑端当前共有 {} 项待办/候选：\n{}", items.len(), lines),
                    "织记待办".into(),
                    Some(format!("同步 {} 条待办", items.len())),
                ));
            }
        }

        // 8. Owner nickname update
        if (trimmed.contains("称呼") || trimmed.contains("昵称"))
            && (trimmed.contains("改成") || trimmed.contains("设为") || trimmed.contains("叫"))
        {
            if let Some(new_name) = extract_name_after(trimmed, &["改成", "设为", "设置为", "改名为", "叫做", "叫"]) {
                if Self::mutations_blocked(root) {
                    return Some(Self::blocked_mutation_reply(root));
                }
                if let Ok(DesktopView::OwnerProfile { profile }) = root.owner_profile() {
                    return match root.set_owner_profile(
                        &new_name,
                        profile.revision.as_ref(),
                        profile.policy_revision,
                    ) {
                        Ok(_) => Some((
                            format!("已将你的称呼更新为「{new_name}」，个人待办筛选已即时生效。"),
                            "织记桌面控制".into(),
                            Some(format!("称呼已更新：{new_name}")),
                        )),
                        Err(err) => Some((
                            format!("更新称呼失败：{}", err.message),
                            "织记桌面控制".into(),
                            None,
                        )),
                    };
                }
            }
        }

        // 9. Audio retention days update (strictly requires Desktop-local confirmation)
        if trimmed.contains("音频") && trimmed.contains("保留") && trimmed.contains("天") {
            if extract_digits(trimmed).is_some() {
                return Some((
                    "修改数据保留期限属于敏感数据策略变更，请在电脑端「设置 → 记忆与资料 → 工作记忆与备份清理」中本地确认修改，暂不支持通过手机远程直接更改。".into(),
                    "织记桌面控制".into(),
                    Some("需在电脑端本地确认".into()),
                ));
            }
        }

        // 10. Memory search
        if trimmed.starts_with("搜索记忆")
            || trimmed.starts_with("查一下记忆")
            || trimmed.starts_with("记忆里关于")
            || trimmed.contains("搜索本机记忆")
        {
            if !Self::memory_display_allowed(root) {
                return Some((
                    "电脑端尚未开启工作记忆，暂无法检索本机记忆。".into(),
                    "织记记忆检索".into(),
                    Some("工作记忆未开启".into()),
                ));
            }
            let query = trimmed
                .trim_start_matches("搜索本机记忆")
                .trim_start_matches("搜索记忆里关于")
                .trim_start_matches("搜索记忆关于")
                .trim_start_matches("搜索记忆")
                .trim_start_matches("查一下记忆里关于")
                .trim_start_matches("查一下记忆")
                .trim_start_matches("记忆里关于")
                .trim_matches(|c: char| matches!(c, '：' | ':' | '的' | ' '))
                .trim();
            if !query.is_empty() {
                return match root.quick_search(query, 6) {
                    Ok(DesktopView::QuickSearchResults { results }) => {
                        if results.evidence.is_empty() && results.events.is_empty() && results.tasks.is_empty() {
                            Some((
                                format!("在电脑端本机记忆中未检索到与「{query}」直接相关的记录。"),
                                "织记记忆检索".into(),
                                Some("0 条命中".into()),
                            ))
                        } else {
                            let mut lines = Vec::new();
                            for (idx, ev) in results.evidence.iter().take(5).enumerate() {
                                let snippet: String = ev.exact_text.chars().take(120).collect();
                                lines.push(format!("[S{}] **{}**：{}", idx + 1, ev.source_label, snippet));
                            }
                            for item in results.events.iter().take(3) {
                                let snippet: String = item.detail.chars().take(120).collect();
                                lines.push(format!("- **{}**：{}", item.title, snippet));
                            }
                            Some((
                                format!("在电脑端本机记忆中找到与「{query}」相关的内容：\n\n{}", lines.join("\n")),
                                "织记记忆检索".into(),
                                Some(format!("命中 {} 条记录", results.evidence.len() + results.events.len())),
                            ))
                        }
                    }
                    Err(err) => Some((
                        format!("检索本机记忆失败：{}", err.message),
                        "织记记忆检索".into(),
                        None,
                    )),
                    _ => None,
                };
            }
        }

        None
    }

    fn work_tasks_inner(
        &self,
        root: &DesktopRoot,
    ) -> Result<(Vec<MobileTaskItem>, Option<String>, bool), TransferError> {
        if !root.profile.memory_allowed(Stage::QueryDisplay) {
            return Ok((
                vec![],
                Some("电脑端尚未开启工作记忆，请在电脑端「设置 → 记忆与资料 → 工作记忆与备份清理」开启后同步待办。".into()),
                false,
            ));
        }
        match root.work_queue(None, None) {
            Ok(DesktopView::WorkQueue {
                tasks, candidates, ..
            }) => {
                let mut items = Vec::new();
                for task in tasks {
                    if matches!(task.state.as_str(), "completed" | "cancelled") {
                        continue;
                    }
                    items.push(MobileTaskItem {
                        id: task.id.to_string(),
                        title: task.title,
                        state: task.state,
                        due_display: Some(task.due_display),
                        is_candidate: false,
                    });
                }
                for cand in candidates {
                    items.push(MobileTaskItem {
                        id: cand.id.to_string(),
                        title: cand.title,
                        state: "candidate".into(),
                        due_display: cand.due_original,
                        is_candidate: true,
                    });
                }
                let hint = if items.is_empty() {
                    Some("电脑端已连接，当前暂无待处理的待办或候选事项。".into())
                } else {
                    None
                };
                Ok((items, hint, true))
            }
            Err(err) if err.code == "owner_profile_required" => Ok((
                vec![],
                Some("请先在电脑端「设置 → 个人与偏好 → 个人称呼与画像」设置你的称呼，即可同步个人待办。".into()),
                false,
            )),
            Err(err) => Ok((vec![], Some(err.message), false)),
            _ => Ok((vec![], None, true)),
        }
    }

    fn relay_to_external_chat(&self, root: &DesktopRoot, prompt: &str) -> Option<(String, String)> {
        let chat = root.chat_service_for_send().ok()?;
        if !chat.ready() {
            return None;
        }
        let provider_label = root
            .agent
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref().map(|a| match a.harness_id {
                    "agy" => "Antigravity CLI".to_owned(),
                    "codex" => "Codex".to_owned(),
                    "pi" => "Pi CLI".to_owned(),
                    "hermes" => "Hermes Agent".to_owned(),
                    other => other.to_owned(),
                })
            })
            .unwrap_or_else(|| "桌面外部代理".into());
        let sent = chat.send(RunId::new(), prompt, &[]).ok()?;
        let (msg_id, mut final_msg) = match sent {
            DesktopView::ChatAccepted { run_id } => {
                let initial = chat.read(run_id).ok().and_then(|v| match v {
                    DesktopView::ChatMessage { message } => Some(message),
                    _ => None,
                });
                (run_id, initial)
            }
            DesktopView::ChatMessage { message } => (message.id, Some(message)),
            _ => return None,
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut cancelled = false;
        while Instant::now() < deadline {
            if root.controls.blocked() || !root.phone_sync.listening() {
                cancelled = true;
                break;
            }
            if let Some(ref msg) = final_msg {
                if matches!(
                    msg.state.as_str(),
                    "answered" | "clarification" | "failed" | "stopped"
                ) {
                    break;
                }
                if msg.state == "awaiting_approval"
                    && let Some(req) = msg.pending_approval.as_ref()
                {
                    let _ = chat.decide_approval(msg_id, &req.request_id, false);
                }
            }
            std::thread::sleep(Duration::from_millis(180));
            if root.controls.blocked() || !root.phone_sync.listening() {
                cancelled = true;
                break;
            }
            match chat.read(msg_id) {
                Ok(DesktopView::ChatMessage { message: next }) => {
                    final_msg = Some(next);
                }
                _ => break,
            }
        }
        let _ = chat.close(msg_id);
        if cancelled {
            return Some((
                "电脑端已停止同步，本次手机对话已取消。".into(),
                provider_label,
            ));
        }
        let final_msg = final_msg?;
        let reply = if let Some(md) = final_msg.markdown.filter(|s| !s.trim().is_empty()) {
            md
        } else if let Some(ast) = final_msg.answer.as_ref() {
            let rendered = render_ast_answer(ast);
            if !rendered.trim().is_empty() {
                rendered
            } else if !final_msg.detail.trim().is_empty() {
                final_msg.detail.clone()
            } else {
                return None;
            }
        } else if !final_msg.detail.trim().is_empty() {
            final_msg.detail.clone()
        } else {
            return None;
        };
        Some((reply, provider_label))
    }

    fn relay_to_builtin_chat(&self, root: &DesktopRoot, prompt: &str) -> Option<(String, String)> {
        let Ok(DesktopView::BuiltinAgentStatus { ready: true, model, .. }) = root.pi.status() else {
            return None;
        };
        let Ok(DesktopView::BuiltinSession { session }) = root.pi.open() else {
            return None;
        };
        let session_id = session.id;
        let send_res = root.pi.send(session_id, prompt);
        if send_res.is_err() {
            let _ = root.pi.close(session_id);
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut reply: Option<String> = None;
        while Instant::now() < deadline {
            if root.controls.blocked() || !root.phone_sync.listening() {
                reply = Some("电脑端已停止同步，本次手机对话已取消。".into());
                break;
            }
            std::thread::sleep(Duration::from_millis(180));
            if root.controls.blocked() || !root.phone_sync.listening() {
                reply = Some("电脑端已停止同步，本次手机对话已取消。".into());
                break;
            }
            let Ok(DesktopView::BuiltinSession { session: cur }) = root.pi.read(session_id) else {
                break;
            };
            if let Some(turn) = cur.turns.last() {
                if !cur.busy && turn.state != "preparing_model" && turn.state != "running" {
                    if !turn.answer.trim().is_empty() {
                        reply = Some(turn.answer.clone());
                    } else if turn.state == "failed" {
                        reply = Some("电脑端内置模型执行失败，请检查电脑端「设置 → 模型与对话」中的模型连接。".into());
                    }
                    break;
                }
            }
        }
        let _ = root.pi.close(session_id);
        let label = model
            .filter(|m| !m.trim().is_empty())
            .map(|m| format!("内置对话助手 ({m})"))
            .unwrap_or_else(|| "内置对话助手".into());
        reply.map(|text| (text, label))
    }

    fn persist_mobile_turn(
        &self,
        root: &DesktopRoot,
        session_id: &str,
        question: &str,
        answer: &str,
        provider: &str,
    ) {
        if Self::mutations_blocked(root) || !Self::memory_persist_allowed(root) {
            return;
        }
        let full_id = if session_id.starts_with("mobile-") {
            session_id.to_owned()
        } else {
            format!("mobile-{session_id}")
        };
        let ts = now_ms();
        let turn_id = format!("m-{}", RunId::new());
        {
            if let Ok(_guard) = root.chat_sessions_lock().lock() {
                let mut sessions = root.load_saved_chat_sessions_unlocked().unwrap_or_default();
                let turn = SavedChatTurn {
                    id: turn_id.clone(),
                    question: question.to_owned(),
                    answer: answer.to_owned(),
                    state: "answered".into(),
                    citations: vec![],
                    tool_steps: vec![],
                    thinking_summary: None,
                    cross_modal_evidence: vec![],
                    cross_modal_links: vec![],
                    decision_evolutions: vec![],
                    open_commitments: vec![],
                    followups: vec![],
                    workspace_view: None,
                    model: Some(provider.to_owned()),
                    created_at_ms: ts,
                };
                let target = if let Some(existing) = sessions.iter_mut().find(|s| s.id == full_id) {
                    existing.turns.push(turn);
                    existing.updated_at_ms = ts;
                    existing.source = Some("mobile".into());
                    existing.clone()
                } else {
                    let preview: String = question.chars().take(48).collect();
                    SavedChatSession {
                        id: full_id.clone(),
                        title: format!("[手机] {preview}"),
                        backend: "mobile".into(),
                        model: Some(provider.to_owned()),
                        updated_at_ms: ts,
                        pinned: false,
                        custom_title: false,
                        source: Some("mobile".into()),
                        turns: vec![turn],
                    }
                };
                if DesktopRoot::upsert_chat_session_in_list(&mut sessions, &target).is_ok() {
                    let _ = root.persist_saved_chat_sessions_unlocked(&sessions);
                }
            }
        }
        let preview: String = question.chars().take(48).collect();
        let memo_body = format!("手机记录：{question}\n\n电脑回复（{provider}）：{answer}");
        let _ = root.kb.upsert_mobile_memo(
            &format!("mobile-session-turn:{full_id}:{turn_id}"),
            &format!("[手机] {preview}"),
            &memo_body,
            None,
            ts as i64,
        );
        root.notify_agent_state_changed();
    }

    fn build_mobile_kb_snapshot(
        &self,
        root: &DesktopRoot,
        month: Option<&str>,
        date: Option<&str>,
        query: Option<&str>,
        archive_mode: Option<&str>,
    ) -> Result<MobileKbSnapshotData, TransferError> {
        if !Self::memory_display_allowed(root) {
            return Ok(MobileKbSnapshotData {
                profile_id: root.profile.identity().profile.to_string(),
                active_dates: vec![],
                nodes: vec![],
                edges: vec![],
                timeline_entries: vec![],
                archived_count: 0,
                duplicate_suggestions_count: 0,
            });
        }
        let mode = match archive_mode {
            Some("archived") => KbArchiveMode::Archived,
            Some("all") => KbArchiveMode::All,
            _ => KbArchiveMode::Active,
        };
        let graph = root
            .kb_list_graph_impl(&KbGraphQuery {
                query: query.map(str::to_owned),
                archive_mode: mode,
                include_unverified: Some(true),
                ..Default::default()
            })
            .unwrap_or(KbGraphSnapshot {
                nodes: vec![],
                edges: vec![],
                matched_ids: vec![],
                total_active_nodes: 0,
                total_archived_nodes: 0,
                duplicate_groups_count: 0,
            });
        let timeline = root
            .kb_query_timeline_impl(&KbTimelineQuery {
                date: date.map(str::to_owned),
                month: month.map(str::to_owned),
                query: query.map(str::to_owned),
                archive_mode: mode,
                ..Default::default()
            })
            .unwrap_or(KbTimelineSnapshot {
                items: vec![],
                active_dates: vec![],
                projects: vec![],
                people: vec![],
                tags: vec![],
                total_active: 0,
                total_archived: 0,
                scoped_active: None,
                scoped_archived: None,
            });
        let mut rel_counts: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
        for e in &graph.edges {
            *rel_counts.entry(e.from.as_str()).or_default() += 1;
            *rel_counts.entry(e.to.as_str()).or_default() += 1;
        }
        let nodes: Vec<MobileKbNode> = graph
            .nodes
            .iter()
            .take(MAX_MOBILE_KB_NODES)
            .map(|n| MobileKbNode {
                id: n.id.chars().take(256).collect(),
                kind: n.kind.chars().take(32).collect(),
                label: n.label.chars().take(200).collect(),
                summary: n.summary.chars().take(1000).collect(),
                tags: n.tags.iter().take(16).map(|t| t.chars().take(48).collect()).collect(),
                aliases: n.aliases.iter().take(16).map(|a| a.chars().take(64).collect()).collect(),
                project_id: n.project_id.clone(),
                role: n.role.clone(),
                verified: n.verified,
                archived: n.archived,
                relation_count: rel_counts.get(n.id.as_str()).copied().unwrap_or(0),
            })
            .collect();
        let edges: Vec<MobileKbEdge> = graph
            .edges
            .iter()
            .take(MAX_MOBILE_KB_EDGES)
            .map(|e| MobileKbEdge {
                id: e.id.chars().take(256).collect(),
                from: e.from.chars().take(256).collect(),
                to: e.to.chars().take(256).collect(),
                relation: e.relation.chars().take(64).collect(),
                relation_label: e.relation_label.chars().take(64).collect(),
                status: e.status.chars().take(64).collect(),
                count: e.count.max(1),
            })
            .collect();
        let timeline_entries: Vec<MobileTimelineItem> = timeline
            .items
            .iter()
            .take(MAX_MOBILE_KB_TIMELINE)
            .map(|t| MobileTimelineItem {
                id: t.id.to_string(),
                entry_type: if t.source_type == "audio"
                    || t.entry_type == "voice"
                    || t.tags.iter().any(|x| x == "语音")
                {
                    "voice".into()
                } else {
                    t.entry_type.chars().take(32).collect()
                },
                source_type: t.source_type.chars().take(32).collect(),
                title: t.title.chars().take(200).collect(),
                body: t.body.chars().take(2000).collect(),
                occurred_date: t.occurred_date.clone(),
                occurred_time: t.occurred_time.chars().take(16).collect(),
                tags: t.tags.iter().take(16).map(|x| x.chars().take(48).collect()).collect(),
                project_label: t.project_label.clone(),
                todo_status: t.todo_status.clone(),
                archived: t.archived,
            })
            .collect();
        Ok(MobileKbSnapshotData {
            profile_id: root.profile.identity().profile.to_string(),
            active_dates: timeline
                .active_dates
                .into_iter()
                .take(MAX_MOBILE_ACTIVE_DATES)
                .collect(),
            nodes,
            edges,
            timeline_entries,
            archived_count: graph.total_archived_nodes.saturating_add(timeline.total_archived),
            duplicate_suggestions_count: graph.duplicate_groups_count,
        })
    }
}

impl MobileCompanionProvider for RootMobileCompanion {
    fn chat(
        &self,
        _device: DeviceId,
        session_id: &str,
        message: &str,
        reference_date: Option<&str>,
    ) -> Result<(String, String, Option<String>), TransferError> {
        let root = self.upgrade()?;
        let trimmed = message.trim();
        let prompt = match reference_date.filter(|d| !d.trim().is_empty()) {
            Some(date) if !trimmed.contains(date) => format!("（参考日期：{date}）{trimmed}"),
            _ => trimmed.to_owned(),
        };

        // 1. Intercept MemoWeave desktop control & settings commands first
        if let Some((reply, provider, summary)) = self.try_desktop_control(&root, trimmed) {
            self.persist_mobile_turn(&root, session_id, trimmed, &reply, &provider);
            return Ok((reply, provider, summary));
        }

        // Enforce Emergency Stop / Startup Cleanup Iron Rule before invoking any LLM or write path.
        if Self::mutations_blocked(&root) {
            return Ok(Self::blocked_mutation_reply(&root));
        }

        // 2. Relay to Desktop's currently active enabled provider first (External Agent OR Built-in Pi)
        let prefers_builtin = root
            .agent_choice
            .as_ref()
            .and_then(|store| store.snapshot().ok())
            .is_some_and(|snap| snap.choice.is_pi());
        let relayed = if prefers_builtin {
            self.relay_to_builtin_chat(&root, &prompt)
                .or_else(|| self.relay_to_external_chat(&root, &prompt))
        } else {
            self.relay_to_external_chat(&root, &prompt)
                .or_else(|| self.relay_to_builtin_chat(&root, &prompt))
        };
        if let Some((reply, provider)) = relayed {
            self.persist_mobile_turn(&root, session_id, trimmed, &reply, &provider);
            return Ok((reply, provider, None));
        }

        // 4. Fallback: search local working memory on Desktop so user gets real grounded info even without an active LLM
        if Self::memory_display_allowed(&root) {
            if let Ok(DesktopView::QuickSearchResults { results }) = root.quick_search(trimmed, 4) {
                if !results.evidence.is_empty() || !results.tasks.is_empty() {
                    let mut lines = Vec::new();
                    for (idx, ev) in results.evidence.iter().take(4).enumerate() {
                        let snippet: String = ev.exact_text.chars().take(120).collect();
                        lines.push(format!("[S{}] **{}**：{}", idx + 1, ev.source_label, snippet));
                    }
                    for task in results.tasks.iter().take(3) {
                        lines.push(format!("- 待办：{}", task.title));
                    }
                    let reply = format!(
                        "电脑端当前未启用对话模型，已为你从电脑本机工作记忆中检索到以下相关片段：\n\n{}\n\n（如需完整 AI 对话，请在电脑端「设置 → 模型与对话」启用内置模型或外部代理。）",
                        lines.join("\n")
                    );
                    self.persist_mobile_turn(&root, session_id, trimmed, &reply, "织记本机记忆");
                    return Ok((reply, "织记本机记忆".into(), Some("已检索电脑记忆".into())));
                }
            }
        }

        if !Self::memory_persist_allowed(&root) {
            let fallback = "电脑端当前未开启工作记忆或对话模型，本次消息未写入电脑端记录。请在电脑端「设置」中开启后再试。".to_owned();
            return Ok((fallback, "织记同步信箱".into(), Some("未开启工作记忆".into())));
        }
        let fallback = "电脑端织记已收到你的消息并同步到电脑端「历史会话」，但电脑端尚未启用可用的对话模型（或外部代理未开启）。你可以在电脑端「设置 → 模型与对话」中启用后继续对话。".to_owned();
        self.persist_mobile_turn(&root, session_id, trimmed, &fallback, "织记同步信箱");
        Ok((fallback, "织记同步信箱".into(), Some("已同步至电脑端".into())))
    }

    fn sync_drafts(
        &self,
        _device: DeviceId,
        drafts: &[MobileDraftItem],
    ) -> Result<(Vec<String>, Vec<MobileChatSessionSummary>), TransferError> {
        let root = self.upgrade()?;
        if !drafts.is_empty()
            && (Self::mutations_blocked(&root) || !Self::memory_persist_allowed(&root))
        {
            return Err(TransferError::Denied);
        }
        let mut synced_ids = Vec::with_capacity(drafts.len());

        let mut sessions = if !drafts.is_empty() {
            let mut kb_memos: Vec<(String, String, String, Option<String>, i64)> = Vec::new();
            let updated_sessions = {
                let _guard = root
                    .chat_sessions_lock()
                    .lock()
                    .map_err(|_| TransferError::Denied)?;
                let mut sessions = root.load_saved_chat_sessions_unlocked().unwrap_or_default();
                let inbox_id = "mobile-handoff-inbox".to_owned();
                let existing_idx = sessions.iter().position(|s| s.id == inbox_id);
                let mut inbox = existing_idx
                    .map(|i| sessions[i].clone())
                    .unwrap_or_else(|| SavedChatSession {
                        id: inbox_id.clone(),
                        title: "来自手机的备忘与对话".into(),
                        backend: "mobile".into(),
                        model: Some("手机同步".into()),
                        updated_at_ms: now_ms(),
                        pinned: false,
                        custom_title: true,
                        source: Some("mobile".into()),
                        turns: vec![],
                    });

                for draft in drafts {
                    let turn_id = format!("mobile-draft-{}", draft.id);
                    let text = draft.text.trim();
                    let draft_ms = chrono::DateTime::parse_from_rfc3339(&draft.updated_at)
                        .map(|dt| dt.timestamp_millis().max(0) as u64)
                        .unwrap_or_else(|_| now_ms());
                    if !text.is_empty() && !inbox.turns.iter().any(|t| t.id == turn_id) {
                        let date_note = draft
                            .reference_date
                            .as_deref()
                            .filter(|d| !d.is_empty())
                            .map(|d| format!(" · 参考日期 {d}"))
                            .unwrap_or_default();
                        inbox.turns.push(SavedChatTurn {
                            id: turn_id.clone(),
                            question: text.to_owned(),
                            answer: format!(
                                "已从手机同步至电脑端织记{date_note}。你可以直接在此会话中继续向 AI 提问或整理。"
                            ),
                            state: "answered".into(),
                            citations: vec![],
                            tool_steps: vec![],
                            thinking_summary: None,
                            cross_modal_evidence: vec![],
                            cross_modal_links: vec![],
                            decision_evolutions: vec![],
                            open_commitments: vec![],
                            followups: vec![],
                            workspace_view: None,
                            model: Some("手机同步".into()),
                            created_at_ms: draft_ms,
                        });
                        inbox.updated_at_ms = inbox.updated_at_ms.max(draft_ms).max(now_ms());
                    }
                    if !text.is_empty() {
                        let preview: String = text.chars().take(48).collect();
                        kb_memos.push((
                            format!("mobile-session-turn:{inbox_id}:{turn_id}"),
                            format!("[手机] {preview}"),
                            text.to_owned(),
                            draft.reference_date.clone(),
                            draft_ms as i64,
                        ));
                    }
                    synced_ids.push(draft.id.clone());
                }
                inbox.source = Some("mobile".into());
                if DesktopRoot::upsert_chat_session_in_list(&mut sessions, &inbox).is_ok() {
                    let _ = root.persist_saved_chat_sessions_unlocked(&sessions);
                }
                sessions
            };
            for (dedupe, title, body, ref_date, draft_ms) in kb_memos {
                let _ = root.kb.upsert_mobile_memo(
                    &dedupe,
                    &title,
                    &body,
                    ref_date.as_deref(),
                    draft_ms,
                );
            }
            root.notify_agent_state_changed();
            root.notify_control_state_changed();
            updated_sessions
        } else if Self::memory_display_allowed(&root) {
            root.load_saved_chat_sessions().unwrap_or_default()
        } else {
            Vec::new()
        };

        if !Self::memory_display_allowed(&root) {
            return Ok((synced_ids, Vec::new()));
        }

        sessions.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        let summaries = sessions
            .into_iter()
            .take(12)
            .map(|s| {
                let preview = s
                    .turns
                    .last()
                    .map(|t| t.question.chars().take(80).collect::<String>());
                MobileChatSessionSummary {
                    id: s.id,
                    title: s.title,
                    backend: s.backend,
                    updated_at_ms: s.updated_at_ms,
                    turn_count: s.turns.len() as u32,
                    preview,
                }
            })
            .collect();

        Ok((synced_ids, summaries))
    }

    fn work_tasks(
        &self,
        _device: DeviceId,
    ) -> Result<(Vec<MobileTaskItem>, Option<String>, bool), TransferError> {
        let root = self.upgrade()?;
        self.work_tasks_inner(&root)
    }

    fn profile_id(&self) -> Option<String> {
        self.upgrade()
            .ok()
            .map(|root| root.profile.identity().profile.to_string())
    }

    fn schedule_query(
        &self,
        _device: DeviceId,
    ) -> Result<memoweave_sync::mobile_schedule::MobileScheduleSnapshotData, TransferError> {
        let root = self.upgrade()?;
        Ok(root.perception.mobile_schedule_snapshot())
    }

    fn hotwords_query(
        &self,
        _device: DeviceId,
    ) -> Result<memoweave_sync::mobile_hotwords::MobileHotwordsSnapshotData, TransferError> {
        let root = self.upgrade()?;
        let kb_term_count = if Self::memory_display_allowed(&root) {
            root.perception_coalescer.kb_hotword_terms().len() as u32
        } else {
            0
        };
        Ok(root.perception.mobile_hotwords_snapshot(kb_term_count))
    }

    fn hotwords_mutate(
        &self,
        _device: DeviceId,
        mutation: &memoweave_sync::mobile_hotwords::MobileHotwordsMutation,
    ) -> Result<memoweave_sync::mobile_hotwords::MobileHotwordsSnapshotData, TransferError> {
        let root = self.upgrade()?;
        if Self::mutations_blocked(&root) {
            return Err(TransferError::Denied);
        }
        let kb_term_count = if Self::memory_display_allowed(&root) {
            root.perception_coalescer.kb_hotword_terms().len() as u32
        } else {
            0
        };
        let snap = root
            .perception
            .apply_mobile_hotwords_mutation(mutation, kb_term_count)
            .map_err(|_| TransferError::Denied)?;
        root.perception_watcher.wake();
        root.notify_control_state_changed();
        root.notify_agent_state_changed();
        Ok(snap)
    }

    fn speaker_claim(
        &self,
        _device: DeviceId,
        claim: &memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimRequest,
    ) -> Result<memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimAckData, TransferError> {
        let root = self.upgrade()?;
        if Self::mutations_blocked(&root) || !Self::memory_persist_allowed(&root) {
            return Err(TransferError::Denied);
        }
        let raw_id = claim.source_id.trim();
        let resolved_source = if speaker_claim_ops::parse_source_key(raw_id).is_some() {
            raw_id.strip_prefix("source:").unwrap_or(raw_id).to_owned()
        } else {
            // Fallback: resolve mobile timeline `item_id` (UUID) -> linked audio SourceRef idempotency key.
            let stripped = raw_id.strip_prefix("timeline:").unwrap_or(raw_id);
            let matched = root
                .kb
                .list_timeline_entries(true)
                .ok()
                .and_then(|entries| {
                    entries
                        .into_iter()
                        .find(|e| e.id.to_string().eq_ignore_ascii_case(stripped))
                })
                .and_then(|e| {
                    e.all_source_refs()
                        .into_iter()
                        .next()
                        .map(|sr| sr.idempotency_key())
                });
            matched.unwrap_or_else(|| raw_id.strip_prefix("source:").unwrap_or(raw_id).to_owned())
        };
        match root.claim_audio_speaker_impl(
            &resolved_source,
            claim.unit_index,
            claim.speaker_cluster_id.as_deref(),
            &claim.person_name,
            None,
            claim.enroll_voiceprint,
        ) {
            Ok(DesktopView::AudioSpeakerClaimed {
                source_id,
                updated_units,
                speaker_label,
                enrolled_voiceprint,
                ..
            }) => {
                root.notify_topics_changed(&["data"]);
                root.notify_control_state_changed();
                Ok(memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimAckData {
                    applied: true,
                    source_id,
                    speaker_label: speaker_label.clone(),
                    updated_units,
                    enrolled_voiceprint,
                    message: format!("已将发言人更新为「{speaker_label}」（更新 {updated_units} 条语音片段）。"),
                })
            }
            Ok(_) => Ok(memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimAckData {
                applied: false,
                source_id: resolved_source,
                speaker_label: String::new(),
                updated_units: 0,
                enrolled_voiceprint: false,
                message: "认领返回结果异常。".into(),
            }),
            Err(err) => Ok(memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimAckData {
                applied: false,
                source_id: resolved_source,
                speaker_label: String::new(),
                updated_units: 0,
                enrolled_voiceprint: false,
                message: err.message,
            }),
        }
    }

    fn kb_query(
        &self,
        _device: DeviceId,
        month: Option<&str>,
        date: Option<&str>,
        query: Option<&str>,
        archive_mode: Option<&str>,
    ) -> Result<MobileKbSnapshotData, TransferError> {
        let root = self.upgrade()?;
        self.build_mobile_kb_snapshot(&root, month, date, query, archive_mode)
    }

    fn kb_mutate(
        &self,
        _device: DeviceId,
        op: &str,
        payload_json: &str,
    ) -> Result<(bool, Option<String>, String, Option<MobileKbSnapshotData>), TransferError> {
        let root = self.upgrade()?;
        if op == "suggest_smart_archive" {
            if !Self::memory_display_allowed(&root) {
                return Ok((
                    false,
                    None,
                    "电脑端尚未开启工作记忆，暂无法生成归档建议。".into(),
                    None,
                ));
            }
        } else if Self::mutations_blocked(&root) || !Self::memory_persist_allowed(&root) {
            return Err(TransferError::Denied);
        }
        let val: serde_json::Value = serde_json::from_str(payload_json).unwrap_or_default();
        let (ok, item_id, summary) = match op {
            "create_timeline_entry" => {
                let input: KbCreateTimelineEntryInput = match serde_json::from_value(val) {
                    Ok(v) => v,
                    Err(_) => return Ok((false, None, "时间线记录参数无效。".into(), None)),
                };
                match root.kb_create_timeline_entry_impl(&input) {
                    Ok(e) => (true, Some(e.id.to_string()), format!("已新增记录：{}", e.title)),
                    Err(err) => (false, None, err.message),
                }
            }
            "update_timeline_entry" => {
                let input: KbUpdateTimelineEntryInput = match serde_json::from_value(val) {
                    Ok(v) => v,
                    Err(_) => return Ok((false, None, "编辑时间线参数无效。".into(), None)),
                };
                match root.kb_update_timeline_entry_impl(&input) {
                    Ok(e) => (true, Some(e.id.to_string()), format!("已更新记录：{}", e.title)),
                    Err(err) => (false, None, err.message),
                }
            }
            "delete_timeline_entry" => {
                let Some(id_str) = val.get("entry_id").and_then(|v| v.as_str()) else {
                    return Ok((false, None, "缺少记录标识。".into(), None));
                };
                let Ok(uuid) = uuid::Uuid::parse_str(id_str) else {
                    return Ok((false, None, "记录标识无效。".into(), None));
                };
                let Ok(eid) = EntityId::try_from(uuid) else {
                    return Ok((false, None, "记录标识无效。".into(), None));
                };
                match root.kb_delete_timeline_entry_impl(eid) {
                    Ok(r) => (true, Some(r.deleted_id), "已删除时间线记录。".into()),
                    Err(err) => (false, None, err.message),
                }
            }
            "toggle_todo" => {
                let Some(id_str) = val.get("entry_id").and_then(|v| v.as_str()) else {
                    return Ok((false, None, "缺少待办标识。".into(), None));
                };
                let Ok(uuid) = uuid::Uuid::parse_str(id_str) else {
                    return Ok((false, None, "待办标识无效。".into(), None));
                };
                let Ok(eid) = EntityId::try_from(uuid) else {
                    return Ok((false, None, "待办标识无效。".into(), None));
                };
                let next_status = val
                    .get("todo_status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("done")
                    .to_owned();
                match root.kb_update_timeline_entry_impl(&KbUpdateTimelineEntryInput {
                    entry_id: eid,
                    entry_type: None,
                    title: None,
                    body: None,
                    occurred_date: None,
                    occurred_time: None,
                    tags: None,
                    project_id: None,
                    person_ids: None,
                    todo_status: Some(Some(next_status.clone())),
                }) {
                    Ok(e) => (
                        true,
                        Some(e.id.to_string()),
                        format!("已更新待办状态：{}", if next_status == "done" { "已完成" } else { "待处理" }),
                    ),
                    Err(err) => (false, None, err.message),
                }
            }
            "create_node" => {
                let input: KbCreateNodeInput = match serde_json::from_value(val) {
                    Ok(v) => v,
                    Err(_) => return Ok((false, None, "创建节点参数无效。".into(), None)),
                };
                match root.kb_create_node_impl(&input) {
                    Ok(n) => (true, Some(n.id), format!("已创建节点：{}", n.label)),
                    Err(err) => (false, None, err.message),
                }
            }
            "update_node" => {
                let input: KbUpdateNodeInput = match serde_json::from_value(val) {
                    Ok(v) => v,
                    Err(_) => return Ok((false, None, "更新节点参数无效。".into(), None)),
                };
                match root.kb_update_node_impl(&input) {
                    Ok(n) => (true, Some(n.id), format!("已更新节点：{}", n.label)),
                    Err(err) => (false, None, err.message),
                }
            }
            "delete_node" => {
                let Some(nid) = val.get("node_id").and_then(|v| v.as_str()) else {
                    return Ok((false, None, "缺少节点标识。".into(), None));
                };
                match root.kb_delete_node_impl(nid) {
                    Ok(r) => (true, Some(r.deleted_id), "已删除知识节点。".into()),
                    Err(err) => (false, None, err.message),
                }
            }
            "archive_items" | "unarchive_items" => {
                let targets: Vec<KbArchiveTarget> = val
                    .get("targets")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let res = if op == "archive_items" {
                    let bucket = val.get("archive_bucket").and_then(|v| v.as_str());
                    let reason = val.get("archive_reason").and_then(|v| v.as_str());
                    root.kb_archive_items_impl(&targets, bucket, reason)
                } else {
                    root.kb_unarchive_items_impl(&targets)
                };
                match res {
                    Ok(r) => (
                        true,
                        None,
                        format!(
                            "{} {} 项记录",
                            if r.archived { "已归档" } else { "已取消归档" },
                            r.affected
                        ),
                    ),
                    Err(err) => (false, None, err.message),
                }
            }
            "smart_curate_graph" => match root.kb_smart_curate_graph_impl() {
                Ok(r) => (true, None, r.summary),
                Err(err) => (false, None, err.message),
            },
            "smart_curate_timeline" => {
                let date = val.get("date").and_then(|v| v.as_str());
                match root.kb_smart_curate_timeline_impl(date) {
                    Ok(r) => (true, Some(r.digest_entry.id.to_string()), r.summary),
                    Err(err) => (false, None, err.message),
                }
            }
            "suggest_smart_archive" => {
                // Strictly read-only preview op (mutates ZERO rows; returns candidate JSON in item_id)
                return match root.kb_suggest_smart_archive_impl() {
                    Ok(list) => {
                        let count = list.len();
                        let candidates: Vec<serde_json::Value> = list
                            .into_iter()
                            .take(60)
                            .map(|s| {
                                serde_json::json!({
                                    "id": s.target_id,
                                    "kind": s.target_kind,
                                    "title": s.title,
                                    "reason": s.reason,
                                    "bucket": s.archive_bucket,
                                })
                            })
                            .collect();
                        let json = serde_json::to_string(&candidates).unwrap_or_else(|_| "[]".into());
                        Ok((
                            true,
                            Some(json),
                            format!("找到 {} 项建议归档候选", count),
                            None,
                        ))
                    }
                    Err(err) => Ok((false, None, err.message, None)),
                };
            }
            "apply_smart_archive" | "smart_archive" => {
                let explicit_targets: Option<Vec<KbArchiveTarget>> = val
                    .get("targets")
                    .and_then(|v| serde_json::from_value::<Vec<KbArchiveTarget>>(v.clone()).ok())
                    .filter(|list| !list.is_empty());
                let explicit_ids: Option<Vec<String>> = val
                    .get("ids")
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok());
                let targets: Vec<KbArchiveTarget> = if let Some(list) = explicit_targets {
                    list
                } else {
                    let suggested = root.kb_suggest_smart_archive_impl().unwrap_or_default();
                    if let Some(ids) = explicit_ids {
                        let id_set: std::collections::BTreeSet<&str> =
                            ids.iter().map(String::as_str).collect();
                        let mut filtered: Vec<KbArchiveTarget> = suggested
                            .into_iter()
                            .filter(|s| id_set.contains(s.target_id.as_str()))
                            .map(|s| KbArchiveTarget {
                                target_kind: s.target_kind,
                                target_id: s.target_id,
                            })
                            .collect();
                        // If any requested ID wasn't in current suggestions (e.g. direct ID), infer kind cleanly
                        let matched_ids: std::collections::BTreeSet<String> =
                            filtered.iter().map(|t| t.target_id.clone()).collect();
                        for raw_id in ids {
                            if matched_ids.contains(&raw_id) || raw_id.trim().is_empty() {
                                continue;
                            }
                            let kind = if uuid::Uuid::parse_str(&raw_id).is_ok() {
                                "timeline"
                            } else {
                                "node"
                            };
                            filtered.push(KbArchiveTarget {
                                target_kind: kind.into(),
                                target_id: raw_id,
                            });
                        }
                        filtered
                    } else {
                        suggested
                            .into_iter()
                            .map(|s| KbArchiveTarget {
                                target_kind: s.target_kind,
                                target_id: s.target_id,
                            })
                            .collect()
                    }
                };
                match root.kb_apply_smart_archive_impl(&targets, None, None) {
                    Ok(r) => (true, None, format!("智能归档完成，共归档 {} 项。", r.affected)),
                    Err(err) => (false, None, err.message),
                }
            }
            "add_voice_bookmark" => {
                let client_bookmark_id = val.get("client_bookmark_id").and_then(|v| v.as_str());
                let created_at_ms = val
                    .get("created_at_ms")
                    .and_then(|v| v.as_i64())
                    .filter(|&ms| ms > 0)
                    .unwrap_or_else(|| now_ms() as i64);
                let offset_ms = val.get("offset_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                let recording_started_ms = val
                    .get("recording_started_ms")
                    .and_then(|v| v.as_i64())
                    .filter(|&ms| ms > 0);
                let category = val.get("category").and_then(|v| v.as_str());
                let label = val.get("label").and_then(|v| v.as_str());
                let note = val.get("note").and_then(|v| v.as_str());
                match root.add_mobile_voice_bookmark_impl(
                    client_bookmark_id,
                    created_at_ms,
                    offset_ms,
                    recording_started_ms,
                    category,
                    label,
                    note,
                ) {
                    Ok(bm) => (
                        true,
                        Some(bm.id),
                        format!("已同步语音重点标记：{}", bm.label),
                    ),
                    Err(err) => (false, None, err.message),
                }
            }
            _ => (false, None, format!("不支持的同步操作：{op}")),
        };
        if ok {
            root.notify_control_state_changed();
            root.notify_agent_state_changed();
        }
        let snap = self
            .build_mobile_kb_snapshot(&root, None, None, None, Some("all"))
            .ok();
        Ok((ok, item_id, summary, snap))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_desktop_control_does_not_hijack_css_explanation_and_still_matches_real_commands() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let companion = RootMobileCompanion {
            root: Arc::downgrade(&root),
        };
        assert!(
            companion
                .try_desktop_control(
                    &root,
                    "请用两句话解释 CSS 中 prefers-color-scheme 实现深色模式的原理（不要执行任何命令）。"
                )
                .is_none(),
            "technical explanation prompt must pass through to LLM"
        );
        let theme_res = companion.try_desktop_control(&root, "把电脑切换到深色模式");
        assert!(theme_res.is_some());
        assert!(theme_res.unwrap().0.contains("深色模式"));

        let local_models_res =
            companion.try_desktop_control(&root, "检查本机语音、OCR 和语义模型状态");
        assert!(local_models_res.is_some());
        let (local_models_text, _, local_models_summary) = local_models_res.unwrap();
        assert!(local_models_text.contains("5 项本地模型状态"));
        assert!(local_models_text.contains("ASR/VAD"));
        assert!(local_models_text.contains("OCR"));
        assert!(local_models_text.contains("Embedding"));
        assert_eq!(
            local_models_summary.as_deref(),
            Some("已读取 5 项本地模型状态")
        );

        let stop_res = companion.try_desktop_control(&root, "紧急停止全部采集");
        assert!(stop_res.is_some());
        assert!(root.controls.blocked());
    }

    #[test]
    fn fn_p1_3_mobile_voice_bookmark_sync_both_orders_and_idempotency() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let pol = root.profile().policy().snapshot().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: pol,
            },
        })
        .unwrap();

        let topic_hits = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let hits_cb = topic_hits.clone();
        root.native_topics_changed(Arc::new(move |topics| {
            hits_cb
                .lock()
                .unwrap()
                .push(topics.iter().map(|s| (*s).to_owned()).collect());
        }));

        let companion = RootMobileCompanion {
            root: Arc::downgrade(&root),
        };
        let device = DeviceId::new();

        // Order A: Phone audio transcribes FIRST -> bookmark arrives SECOND -> attaches immediately!
        let t_audio_a = 1_766_464_000_000i64;
        let src_a = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let seg_a = root
            .perception_coalescer
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "讨论北极星项目下周五上线节点与压测清单",
                Some(src_a.clone()),
                t_audio_a,
            )
            .expect("mobile audio segment A");

        let payload_a = serde_json::json!({
            "client_bookmark_id": "bm-online-001",
            "created_at_ms": t_audio_a + 7_000,
            "offset_ms": 7_000,
            "category": "todo",
            "label": "确认压测清单",
            "note": "周五前完成"
        })
        .to_string();
        let (ok_a, id_a, _, _) = companion
            .kb_mutate(device, "add_voice_bookmark", &payload_a)
            .unwrap();
        assert!(ok_a);
        assert_eq!(id_a.as_deref(), Some("mob-bm-bm-online-001"));
        assert!(
            topic_hits
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.iter().any(|s| s == "data")),
            "add_voice_bookmark must emit topics_changed(['data'])"
        );

        let DesktopView::VoiceBookmarks { bookmarks: bms_a } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ListVoiceBookmarks {
                    source_id: None,
                    timeline_entry_id: Some(seg_a.entry_id.to_string()),
                },
            })
            .unwrap()
        else {
            panic!("expected VoiceBookmarks");
        };
        assert_eq!(bms_a.len(), 1);
        assert_eq!(bms_a[0].id, "mob-bm-bm-online-001");
        assert_eq!(bms_a[0].category, "action");
        assert_eq!(bms_a[0].offset_ms, 7_000);
        assert_eq!(bms_a[0].label, "确认压测清单");
        assert_eq!(bms_a[0].note, "周五前完成");
        assert_eq!(
            bms_a[0].source_id.as_deref(),
            Some(src_a.idempotency_key().as_str())
        );

        // Idempotency: re-sending exact same client_bookmark_id updates in place with ZERO duplicates!
        let payload_a_dup = serde_json::json!({
            "client_bookmark_id": "bm-online-001",
            "created_at_ms": t_audio_a + 7_000,
            "offset_ms": 7_000,
            "category": "todo",
            "label": "确认压测清单",
            "note": "周五下午前完成"
        })
        .to_string();
        let (ok_dup, _, _, _) = companion
            .kb_mutate(device, "add_voice_bookmark", &payload_a_dup)
            .unwrap();
        assert!(ok_dup);
        let DesktopView::VoiceBookmarks {
            bookmarks: bms_a_after,
        } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ListVoiceBookmarks {
                    source_id: None,
                    timeline_entry_id: Some(seg_a.entry_id.to_string()),
                },
            })
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(bms_a_after.len(), 1, "duplicate client_bookmark_id must not duplicate");
        assert_eq!(bms_a_after[0].note, "周五下午前完成");

        // Order B: Bookmark arrives FIRST (offline outbox flush) -> phone audio transcribes SECOND!
        let t_audio_b = t_audio_a + 7_200_000; // +2 hours later (outside window of A)
        let payload_b = serde_json::json!({
            "client_bookmark_id": "bm-offline-002",
            "created_at_ms": t_audio_b + 12_000,
            "offset_ms": 12_000,
            "category": "highlight",
            "label": "重点",
            "note": ""
        })
        .to_string();
        let (ok_b, id_b, _, _) = companion
            .kb_mutate(device, "add_voice_bookmark", &payload_b)
            .unwrap();
        assert!(ok_b);
        assert_eq!(id_b.as_deref(), Some("mob-bm-bm-offline-002"));

        // Before audio arrives, bookmark is persisted in pending state (timeline_entry_id == None).
        let DesktopView::VoiceBookmarks { bookmarks: all_bms } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ListVoiceBookmarks {
                    source_id: None,
                    timeline_entry_id: None,
                },
            })
            .unwrap()
        else {
            panic!();
        };
        let pending_b = all_bms
            .iter()
            .find(|b| b.id == "mob-bm-bm-offline-002")
            .expect("pending offline bookmark must be persisted");
        assert!(pending_b.timeline_entry_id.is_none());
        assert_eq!(
            pending_b.source_id.as_deref(),
            Some(format!("mobile-bm-pending:{}", t_audio_b + 12_000).as_str())
        );

        // Now phone audio transcribes and calls attach_pending_mobile_bookmarks!
        let src_b = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 2,
        };
        let seg_b = root
            .perception_coalescer
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "客户现场沟通过程中的重点反馈记录",
                Some(src_b.clone()),
                t_audio_b,
            )
            .expect("mobile audio segment B");
        let attached = crate::audio_bookmarks::attach_pending_mobile_bookmarks(
            root.kb_store_for_test(),
            seg_b.entry_id,
            &src_b.idempotency_key(),
            t_audio_b,
        )
        .unwrap();
        assert_eq!(attached, 1);

        let DesktopView::VoiceBookmarks { bookmarks: bms_b } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ListVoiceBookmarks {
                    source_id: None,
                    timeline_entry_id: Some(seg_b.entry_id.to_string()),
                },
            })
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(bms_b.len(), 1);
        assert_eq!(bms_b[0].id, "mob-bm-bm-offline-002");
        assert_eq!(bms_b[0].offset_ms, 12_000);
        assert_eq!(bms_b[0].label, "重点");
        assert_eq!(
            bms_b[0].source_id.as_deref(),
            Some(src_b.idempotency_key().as_str())
        );

        // Duplicate retry after attachment must remain idempotent and keep timeline_entry_id attached!
        let (ok_b_dup, _, _, _) = companion
            .kb_mutate(device, "add_voice_bookmark", &payload_b)
            .unwrap();
        assert!(ok_b_dup);
        let DesktopView::VoiceBookmarks {
            bookmarks: bms_b_dup,
        } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ListVoiceBookmarks {
                    source_id: None,
                    timeline_entry_id: Some(seg_b.entry_id.to_string()),
                },
            })
            .unwrap()
        else {
            panic!();
        };
        assert_eq!(bms_b_dup.len(), 1);
    }

    #[test]
    fn p1_emergency_stop_blocks_all_mobile_companion_mutations_and_remote_unblock() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let pol = root.profile().policy().snapshot().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: pol,
            },
        })
        .unwrap();

        let companion = RootMobileCompanion {
            root: Arc::downgrade(&root),
        };
        let device = DeviceId::new();

        // Seed baseline state while active: 1 KB node + 1 saved mobile chat session + 1 hotword.
        let (ok_seed, seeded_node_id, _, _) = companion
            .kb_mutate(
                device,
                "create_node",
                &serde_json::json!({
                    "kind": "project",
                    "title": "北极星基线项目",
                    "summary": "用于验证紧急停止防篡改边界"
                })
                .to_string(),
            )
            .unwrap();
        assert!(ok_seed);
        let seeded_node_id = seeded_node_id.expect("seeded node id");
        let _ = companion
            .chat(device, "pre-stop-sess", "基线记录：准备上线检查", None)
            .unwrap();
        let baseline_sessions = root.load_saved_chat_sessions().unwrap().len();
        let baseline_timeline = root.kb.list_timeline_entries(false).unwrap().len();
        let baseline_nodes = root.kb.list_nodes(false).unwrap().len();
        let baseline_audio_days = root.profile.retention().policy().unwrap().audio_days;
        let baseline_hotwords = root.perception.hotwords();
        assert!(baseline_sessions >= 1);

        let mobile_cmds = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let mobile_cmds_cb = mobile_cmds.clone();
        root.native_mobile_command(Arc::new(move |val| {
            mobile_cmds_cb.lock().unwrap().push(val);
        }));

        // 1. Stop-only chat cue ("紧急停止全部采集") MUST succeed even from mobile,
        //    AND must NOT write a post-stop chat turn or mobile memo!
        let (stop_reply, _, _) = companion
            .chat(device, "stop-sess", "紧急停止全部采集", None)
            .unwrap();
        assert!(stop_reply.contains("紧急停止"));
        assert!(root.controls.blocked());
        assert_eq!(root.load_saved_chat_sessions().unwrap().len(), baseline_sessions);
        assert_eq!(root.kb.list_timeline_entries(false).unwrap().len(), baseline_timeline);

        // 2. Remote unblock / resume / retention change / theme / owner / proactive / free-form chat
        //    MUST ALL be blocked while Emergency Stop is active!
        for blocked_cmd in [
            "解除紧急停止",
            "恢复后台",
            "恢复采集",
            "把音频保留 1 天",
            "把电脑切换到深色模式",
            "把我的称呼改成远程篡改",
            "开启主动感知",
            "随便记录一句不应该写入的话",
        ] {
            let _ = companion
                .chat(device, "after-stop-sess", blocked_cmd, None)
                .unwrap();
            assert!(
                root.controls.blocked(),
                "Emergency Stop must never be lifted remotely by `{blocked_cmd}`"
            );
        }
        assert!(
            mobile_cmds.lock().unwrap().is_empty(),
            "theme command must not fire during Emergency Stop"
        );
        assert_eq!(
            root.profile.retention().policy().unwrap().audio_days,
            baseline_audio_days,
            "retention days must not change remotely"
        );
        assert_eq!(
            root.load_saved_chat_sessions().unwrap().len(),
            baseline_sessions,
            "chat turns must not persist during Emergency Stop"
        );
        assert_eq!(
            root.kb.list_timeline_entries(false).unwrap().len(),
            baseline_timeline,
            "mobile memos must not write during Emergency Stop"
        );

        // 3. All mutating KB / draft / hotword / speaker-claim RPCs MUST fail closed with Denied!
        assert!(matches!(
            companion.kb_mutate(
                device,
                "create_timeline_entry",
                &serde_json::json!({
                    "entry_type": "note",
                    "title": "急停期间非法写入",
                    "body": "should fail",
                    "occurred_date": "2026-12-25",
                    "occurred_time": "10:00"
                })
                .to_string(),
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.kb_mutate(
                device,
                "delete_node",
                &serde_json::json!({ "node_id": seeded_node_id }).to_string(),
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.kb_mutate(
                device,
                "add_voice_bookmark",
                &serde_json::json!({
                    "client_bookmark_id": "bm-blocked",
                    "created_at_ms": 1_766_500_000_000i64,
                    "offset_ms": 1000,
                    "label": "不应写入"
                })
                .to_string(),
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.hotwords_mutate(
                device,
                &memoweave_sync::mobile_hotwords::MobileHotwordsMutation {
                    hotword_correction_enabled: true,
                    hotword_use_kb_names: true,
                    hotword_fuzzy_pinyin: true,
                    hotwords: vec!["非法热词".into()],
                    client_updated_at_ms: 1_766_500_000_000,
                },
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.speaker_claim(
                device,
                &memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimRequest {
                    source_id: "source:nonexistent".into(),
                    unit_index: Some(0),
                    speaker_cluster_id: Some("spk-0".into()),
                    person_name: "非法认领".into(),
                    enroll_voiceprint: Some(false),
                    claimed_at_ms: 1_766_500_000_000,
                },
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.sync_drafts(
                device,
                &[MobileDraftItem {
                    id: "draft-blocked".into(),
                    text: "急停期间不应写入草稿".into(),
                    reference_date: None,
                    updated_at: "2026-12-25T10:00:00Z".into(),
                }],
            ),
            Err(TransferError::Denied)
        ));

        // Verify ZERO mutations occurred across KB, chat sessions, and hotwords.
        assert_eq!(root.kb.list_nodes(false).unwrap().len(), baseline_nodes);
        assert!(root.kb.get_node(&seeded_node_id).unwrap().is_some());
        assert_eq!(root.kb.list_timeline_entries(false).unwrap().len(), baseline_timeline);
        assert_eq!(root.load_saved_chat_sessions().unwrap().len(), baseline_sessions);
        assert_eq!(root.perception.hotwords(), baseline_hotwords);

        // 4. Strictly read-only endpoints (`suggest_smart_archive` + empty `sync_drafts` poll)
        //    remain available while stopped when memory display is enabled.
        let (ok_preview, _, _, preview_snap) = companion
            .kb_mutate(device, "suggest_smart_archive", "{}")
            .unwrap();
        assert!(ok_preview);
        assert!(preview_snap.is_none());
        let (synced_ids, recent) = companion.sync_drafts(device, &[]).unwrap();
        assert!(synced_ids.is_empty());
        assert!(!recent.is_empty());
    }

    #[test]
    fn p1_p2_memory_disabled_blocks_mobile_writes_and_redacts_recent_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let pol = root.profile().policy().snapshot().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: pol,
            },
        })
        .unwrap();

        let companion = RootMobileCompanion {
            root: Arc::downgrade(&root),
        };
        let device = DeviceId::new();

        // Seed a saved chat session + KB node while memory is ON.
        let _ = companion
            .chat(device, "secret-sess", "机密并购方案讨论纪要", None)
            .unwrap();
        let (ok_node, node_id, _, _) = companion
            .kb_mutate(
                device,
                "create_node",
                &serde_json::json!({
                    "kind": "project",
                    "title": "机密项目A",
                    "summary": "关闭记忆后不可读写"
                })
                .to_string(),
            )
            .unwrap();
        assert!(ok_node);
        let node_id = node_id.unwrap();
        let baseline_sessions = root.load_saved_chat_sessions().unwrap().len();
        let baseline_timeline = root.kb.list_timeline_entries(false).unwrap().len();
        assert!(baseline_sessions >= 1);

        // Now disable Desktop working memory!
        let pol2 = root.profile().policy().snapshot().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: false,
                expected_policy: pol2,
            },
        })
        .unwrap();

        // P2 #2: Empty `sync_drafts` poll MUST return ZERO saved chat sessions when memory is OFF!
        let (synced_ids, recent_sessions) = companion.sync_drafts(device, &[]).unwrap();
        assert!(synced_ids.is_empty());
        assert!(
            recent_sessions.is_empty(),
            "recent_sessions must be empty when memory display is disabled, got {recent_sessions:?}"
        );

        // `kb_query` and `suggest_smart_archive` must expose ZERO data when memory is OFF.
        let kb_snap = companion.kb_query(device, None, None, None, Some("all")).unwrap();
        assert!(kb_snap.nodes.is_empty());
        assert!(kb_snap.timeline_entries.is_empty());
        let (ok_sug, _, _, _) = companion
            .kb_mutate(device, "suggest_smart_archive", "{}")
            .unwrap();
        assert!(!ok_sug);

        // P1 #1: All writes MUST fail closed when Stage::Persist is disabled!
        assert!(matches!(
            companion.sync_drafts(
                device,
                &[MobileDraftItem {
                    id: "draft-mem-off".into(),
                    text: "关闭记忆期间不应写入".into(),
                    reference_date: None,
                    updated_at: "2026-12-25T10:00:00Z".into(),
                }],
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.kb_mutate(
                device,
                "create_timeline_entry",
                &serde_json::json!({
                    "entry_type": "note",
                    "title": "关闭记忆不应写入",
                    "body": "blocked",
                    "occurred_date": "2026-12-25",
                    "occurred_time": "11:00"
                })
                .to_string(),
            ),
            Err(TransferError::Denied)
        ));
        assert!(matches!(
            companion.kb_mutate(
                device,
                "delete_node",
                &serde_json::json!({ "node_id": node_id }).to_string(),
            ),
            Err(TransferError::Denied)
        ));
        // ASR hotwords live in perception_policy (matching DesktopAction::SavePerceptionPolicy),
        // so hotwords_query / hotwords_mutate stay usable with memory OFF while redacting kb_term_count to 0
        // (Emergency Stop blocking for hotwords_mutate is asserted in the Emergency Stop test above).
        let hw_q = companion.hotwords_query(device).unwrap();
        assert_eq!(hw_q.kb_term_count, 0);
        let hw_m = companion
            .hotwords_mutate(
                device,
                &memoweave_sync::mobile_hotwords::MobileHotwordsMutation {
                    hotword_correction_enabled: true,
                    hotword_use_kb_names: true,
                    hotword_fuzzy_pinyin: true,
                    hotwords: vec!["语音纠错词".into()],
                    client_updated_at_ms: 1_766_500_000_000,
                },
            )
            .unwrap();
        assert_eq!(hw_m.kb_term_count, 0);
        assert_eq!(hw_m.hotwords, vec!["语音纠错词".to_owned()]);
        assert!(matches!(
            companion.speaker_claim(
                device,
                &memoweave_sync::mobile_speaker_claim::MobileSpeakerClaimRequest {
                    source_id: "source:nonexistent".into(),
                    unit_index: Some(0),
                    speaker_cluster_id: Some("spk-0".into()),
                    person_name: "禁用记忆认领".into(),
                    enroll_voiceprint: Some(false),
                    claimed_at_ms: 1_766_500_000_000,
                },
            ),
            Err(TransferError::Denied)
        ));

        // Mobile chat fallback must NOT persist turns or mobile memos when memory is disabled.
        let (chat_reply, _, _) = companion
            .chat(device, "mem-off-sess", "关闭记忆时的普通消息", None)
            .unwrap();
        assert!(chat_reply.contains("未开启工作记忆"));
        assert_eq!(root.load_saved_chat_sessions().unwrap().len(), baseline_sessions);
        assert_eq!(root.kb.list_timeline_entries(false).unwrap().len(), baseline_timeline);
    }

    #[test]
    fn p1_remote_capture_resume_and_retention_change_always_require_desktop_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let pol = root.profile().policy().snapshot().unwrap().epochs.policy;
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: pol,
            },
        })
        .unwrap();

        let companion = RootMobileCompanion {
            root: Arc::downgrade(&root),
        };
        let device = DeviceId::new();

        // Pause capture via mobile (defensive stop cue is allowed), then attempt remote resume.
        let (pause_reply, _, _) = companion
            .chat(device, "ctrl-sess", "暂停全部采集", None)
            .unwrap();
        assert!(pause_reply.contains("暂停"));
        assert!(root.capture_admission.capture_paused());

        let (resume_reply, _, summary) = companion
            .chat(device, "ctrl-sess", "恢复采集", None)
            .unwrap();
        assert!(resume_reply.contains("本地确认"));
        assert_eq!(summary.as_deref(), Some("需在电脑端本地确认"));
        assert!(
            root.capture_admission.capture_paused(),
            "capture pause must NEVER be resumed remotely over LAN chat"
        );

        // Attempt remote retention-days shrink even when NOT stopped -> must be refused!
        let before_audio_days = root.profile.retention().policy().unwrap().audio_days;
        let (ret_reply, _, ret_summary) = companion
            .chat(device, "ctrl-sess", "音频保留 1 天", None)
            .unwrap();
        assert!(ret_reply.contains("本地确认"));
        assert_eq!(ret_summary.as_deref(), Some("需在电脑端本地确认"));
        assert_eq!(
            root.profile.retention().policy().unwrap().audio_days,
            before_audio_days,
            "retention days must NEVER be altered remotely over LAN chat"
        );
    }
}
