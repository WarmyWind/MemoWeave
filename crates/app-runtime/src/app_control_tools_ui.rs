//! UI Preferences, Scoped Knowledge Export & Workspace Navigation tools for `AppControlRegistry`.
use crate::{
    app_control_registry::{RiskTier, ToolSpec},
    desktop_root::DesktopRoot,
    kb_scoped_export::{ScopedExportRequest, is_within_managed_exports},
};
use memoweave_desktop::{
    UI_FONT_SIZE_MAX_PX, UI_FONT_SIZE_MIN_PX, UiError, error, normalize_ui_hex_color,
};
use memoweave_policy::Stage;
use serde_json::{Value, json};

/// Exact canonical `settingsTargets` keys from `apps/windows/src/features/settings/settingsMeta.tsx`.
pub(crate) const VALID_SETTINGS_TARGETS: &[&str] = &[
    "capture",
    "audio",
    "microphone",
    "meeting_dual_track",
    "voice",
    "screen",
    "perception",
    "watchlist",
    "phone",
    "memory",
    "memory_switch",
    "import",
    "watched_folders",
    "retention",
    "backup",
    "model",
    "external_agents",
    "builtin_llm",
    "personal",
    "owner",
    "reminders",
    "briefings",
    "ergonomics",
    "app_update",
    "appearance",
    "theme",
    "font_size",
    "onboarding",
    "advanced",
    "dev_integrations",
    "local_mcp",
    "telemetry",
    "methods",
    "system_maintenance",
    "runtime",
    "semantic",
    "migration",
];

fn resolve_palette_color(raw: &str, is_primary: bool) -> Result<String, UiError> {
    let trimmed = raw.trim();
    if let Some(hex) = normalize_ui_hex_color(trimmed) {
        return Ok(hex);
    }
    let lc = trimmed.to_ascii_lowercase();
    let mapped = match lc.as_str() {
        "blue" | "classic" | "classic_blue" | "经典蓝" => {
            if is_primary { "#1D6FD8" } else { "#0F7B6C" }
        }
        "teal" | "cyan" | "松石青" => {
            if is_primary { "#0F7B6C" } else { "#2383E2" }
        }
        "amber" | "gold" | "琥珀金" => {
            if is_primary { "#C98518" } else { "#0F7B6C" }
        }
        "slate" | "gray" | "grey" | "石墨灰" => {
            if is_primary { "#475569" } else { "#1D6FD8" }
        }
        "ink" | "mono" | "dark_gray" | "极简墨" => {
            if is_primary { "#2F2F2F" } else { "#5A6673" }
        }
        "purple" | "violet" | "静谧紫" => {
            if is_primary { "#6940A5" } else { "#AD1A72" }
        }
        _ => {
            return Err(error(
                "invalid_color",
                "不支持的颜色值，请使用 #RRGGBB 十六进制色值或内置色板名（经典蓝/松石青/琥珀金/石墨灰/极简墨/静谧紫）。",
            ));
        }
    };
    Ok(mapped.to_owned())
}

fn preset_font_size(preset: &str) -> Result<u8, UiError> {
    match preset.trim().to_ascii_lowercase().as_str() {
        "small" | "compact" | "小" | "偏小" => Ok(13),
        "standard" | "default" | "medium" | "标准" | "默认" => Ok(14),
        "comfortable" | "cozy" | "舒适" | "适中" => Ok(16),
        "large" | "big" | "大" | "偏大" => Ok(18),
        "xlarge" | "xl" | "huge" | "特大" | "超大" => Ok(20),
        _ => Err(error(
            "invalid_font_preset",
            "font_preset 仅支持 small(13)、standard(14)、comfortable(16)、large(18) 或 xlarge(20)。",
        )),
    }
}

fn risk_ui_preferences(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("get") {
        "get" => RiskTier::ReadOnly,
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_ui_preferences(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("get") {
        "set" => &["appearance"],
        _ => &[],
    }
}

fn exec_ui_preferences(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("get")
        .trim();
    match action {
        "get" => {
            let prefs = root.ui_preferences_store().get();
            Ok(json!({ "preferences": prefs }))
        }
        "set" => {
            let mut next = root.ui_preferences_store().get();
            if let Some(mode) = args.get("mode").and_then(Value::as_str) {
                next.mode = mode.trim().to_ascii_lowercase();
            }
            if let Some(shape) = args.get("shape").and_then(Value::as_str) {
                next.shape = shape.trim().to_ascii_lowercase();
            }
            if let Some(primary) = args.get("primary").and_then(Value::as_str) {
                next.primary = resolve_palette_color(primary, true)?;
            }
            if let Some(secondary) = args.get("secondary").and_then(Value::as_str) {
                next.secondary = resolve_palette_color(secondary, false)?;
            }
            if let Some(preset) = args.get("font_preset").and_then(Value::as_str) {
                next.font_size_px = preset_font_size(preset)?;
            }
            if let Some(px) = args.get("font_size_px").and_then(Value::as_u64) {
                let px_u8 = px.min(u8::MAX as u64) as u8;
                next.font_size_px = px_u8.clamp(UI_FONT_SIZE_MIN_PX, UI_FONT_SIZE_MAX_PX);
            }
            let (previous, current) = root.save_ui_preferences_impl(next)?;
            Ok(json!({
                "previous": previous,
                "current": current,
                "undo_available": true,
                "message": format!(
                    "已更新界面偏好：字体 {}px，主题 {}，形态 {}。",
                    current.font_size_px, current.mode, current.shape
                ),
            }))
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_ui_preferences 仅支持 action: get 或 set。",
        )),
    }
}

pub(crate) fn risk_export_knowledge_with_root(root: Option<&DesktopRoot>, args: &Value) -> RiskTier {
    let custom_dir = args
        .get("output_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(dir) = custom_dir else {
        return RiskTier::ReversibleLocal;
    };
    if let Some(r) = root
        && is_within_managed_exports(r.profile().directory(), Some(dir))
    {
        return RiskTier::ReversibleLocal;
    }
    RiskTier::ApprovalRequired
}

fn risk_export_knowledge_static(args: &Value) -> RiskTier {
    risk_export_knowledge_with_root(None, args)
}

fn topics_empty(_args: &Value) -> &'static [&'static str] {
    &[]
}

fn exec_export_knowledge(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法导出知识库或时间线档案。",
        ));
    }
    let req: ScopedExportRequest = serde_json::from_value(args.clone())
        .map_err(|_| error("invalid_arguments", "导出参数格式无效。"))?;
    let res = root.export_scoped_knowledge(&req)?;
    serde_json::to_value(res).map_err(|_| error("export_failed", "序列化导出结果失败。"))
}

fn risk_navigate(_args: &Value) -> RiskTier {
    RiskTier::ReversibleLocal
}

fn exec_workspace_navigate(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("navigate")
        .trim();
    if action != "navigate" {
        return Err(error(
            "invalid_action",
            "memoweave_workspace_navigate 仅支持 action: navigate。",
        ));
    }
    let page = args
        .get("page")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !matches!(page, "chat" | "timeline" | "graph" | "people" | "settings") {
        return Err(error(
            "invalid_arguments",
            "page 必须是 chat、timeline、graph、people 或 settings 之一。",
        ));
    }
    let settings_target = match args
        .get("settings_target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(target) => {
            if !VALID_SETTINGS_TARGETS.contains(&target) {
                return Err(error(
                    "invalid_arguments",
                    &format!(
                        "不支持的设置子页面「{target}」，请使用有效的 settings_target（如 appearance、builtin_llm、capture、retention、backup、phone、local_mcp、watched_folders 等）。"
                    ),
                ));
            }
            Some(target.to_owned())
        }
        None => None,
    };
    let node_id = args
        .get("node_id")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 256);
    let report_id = args
        .get("report_id")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 128);
    let payload = json!({
        "page": page,
        "settings_target": settings_target,
        "node_id": node_id,
        "report_id": report_id,
    });
    root.emit_workspace_navigate(payload.clone());
    Ok(json!({
        "navigated": true,
        "target": payload,
    }))
}

pub(crate) fn ui_domain_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "memoweave_ui_preferences",
            description: "Read or update MemoWeave UI appearance preferences including global font size (12-22px or presets small/standard/comfortable/large/xlarge), light/dark/system mode, control shape, and theme palette colors. Changes persist immediately and update the live UI.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["get", "set"],
                        "description": "Whether to read current UI preferences or update them."
                    },
                    "font_size_px": {
                        "type": "integer",
                        "minimum": 12,
                        "maximum": 22,
                        "description": "Global UI font size in pixels (12 to 22, default 14)."
                    },
                    "font_preset": {
                        "type": "string",
                        "enum": ["small", "standard", "comfortable", "large", "xlarge"],
                        "description": "Friendly font preset: small(13px), standard(14px), comfortable(16px), large(18px), xlarge(20px)."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["light", "dark", "system"],
                        "description": "Color mode."
                    },
                    "shape": {
                        "type": "string",
                        "enum": ["stacked", "cut", "round"],
                        "description": "UI control corner shape style."
                    },
                    "primary": {
                        "type": "string",
                        "description": "Primary theme color hex (#RRGGBB) or palette name (经典蓝/松石青/琥珀金/石墨灰/极简墨/静谧紫)."
                    },
                    "secondary": {
                        "type": "string",
                        "description": "Secondary theme color hex (#RRGGBB) or palette name."
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_ui_preferences,
            topics_classifier: topics_ui_preferences,
            execute: exec_ui_preferences,
        },
        ToolSpec {
            name: "memoweave_export_knowledge",
            description: "Export MemoWeave knowledge graph, a specific project/entity subgraph (1-2 hops with linked timeline), or the full timeline to Markdown, JSON, or an Obsidian Markdown Vault under managed exports/. Returns status='ambiguous' with candidates when multiple nodes match a fuzzy query.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query_or_project": {
                        "type": "string",
                        "description": "Optional project name, entity title, alias, or node ID to fuzzy-match and export as a scoped subgraph."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["all", "graph", "timeline", "project", "subgraph"],
                        "description": "Export scope (defaults to 'subgraph' when query_or_project is given, otherwise 'all')."
                    },
                    "hops": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 2,
                        "description": "Neighbor hop depth (1 or 2, default 1) when exporting a project or subgraph."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["markdown", "json", "obsidian_vault"],
                        "description": "Output format (default 'markdown')."
                    },
                    "archive_mode": {
                        "type": "string",
                        "enum": ["active", "all", "archived"],
                        "description": "Which archive states to include (default 'active')."
                    },
                    "output_dir": {
                        "type": "string",
                        "description": "Optional custom output directory. Defaults to managed <profile>/exports/; directories outside managed exports require explicit user approval."
                    }
                },
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_export_knowledge_static,
            topics_classifier: topics_empty,
            execute: exec_export_knowledge,
        },
        ToolSpec {
            name: "memoweave_workspace_navigate",
            description: "Navigate the live MemoWeave desktop UI to a workspace page (chat, timeline, graph, people, or settings), optionally focusing a settings tab, graph node, or report.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["navigate"],
                        "description": "Navigation action (defaults to 'navigate')."
                    },
                    "page": {
                        "type": "string",
                        "enum": ["chat", "timeline", "graph", "people", "settings"],
                        "description": "Target workspace page."
                    },
                    "settings_target": {
                        "type": "string",
                        "enum": VALID_SETTINGS_TARGETS,
                        "description": "Optional settings sub-tab matching settingsMeta.tsx settingsTargets (e.g., appearance, builtin_llm, external_agents, capture, audio, screen, phone, import, watched_folders, retention, backup, local_mcp)."
                    },
                    "node_id": {
                        "type": "string",
                        "description": "Optional knowledge graph node ID to focus when navigating to graph."
                    },
                    "report_id": {
                        "type": "string",
                        "description": "Optional work report ID to open."
                    }
                },
                "required": ["page"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_navigate,
            topics_classifier: topics_empty,
            execute: exec_workspace_navigate,
        },
    ]
}
