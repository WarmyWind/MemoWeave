//! Single Source of Truth (`AppControlRegistry`) for ALL AI-callable MemoWeave control tools.
//!
//! Every user-facing AI capability is defined ONCE here (`ToolSpec`) and automatically exposed:
//! 1. In-process to built-in Pi via `ToolBroker` Function Calling (`build_tool_registrations`), and
//! 2. Over the controlled loopback bridge (`GET /v1/tools/list`, `POST /v1/tools/call`) for MCP
//!    harnesses (Codex, Antigravity, Hermes, external Pi, and opt-in Local MCP clients).
//!
//! Compile-time coverage across every `DesktopAction` variant is enforced by
//! `app_control_coverage_tests.rs`.
use crate::{
    app_control_tools_kb::kb_domain_tools,
    app_control_tools_ops::{ops_domain_tools, risk_capture_and_perception_with_root},
    app_control_tools_ui::{risk_export_knowledge_with_root, ui_domain_tools},
    desktop_root::DesktopRoot,
};
use memoweave_agent_host::{ParameterKind, ToolError, ToolImpactResolver, ToolRegistration};
use memoweave_desktop::UiError;
use memoweave_policy::{Channel, Resource, session_permissions::ToolImpact};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

/// Three-tier risk governance enforced uniformly across Function Calling and MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    /// Safe read-only inspection; allowed even while global emergency-stop is active.
    ReadOnly,
    /// Local reversible state mutation; executes directly unless globally stopped.
    ReversibleLocal,
    /// Sensitive or external-boundary operation; always requires explicit user approval.
    ApprovalRequired,
}

impl RiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReversibleLocal => "reversible_local",
            Self::ApprovalRequired => "approval_required",
        }
    }

    pub fn to_tool_impact(self) -> ToolImpact {
        match self {
            // ReadOnly & ReversibleLocal execute directly in RequestApproval mode (subject to Core guards).
            Self::ReadOnly | Self::ReversibleLocal => ToolImpact::Read,
            // ApprovalRequired triggers Core's explicit approval ticket flow in RequestApproval & AutoApprove.
            Self::ApprovalRequired => ToolImpact::Execute,
        }
    }
}

/// Canonical definition of one MemoWeave AI control tool.
#[derive(Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub default_risk_tier: RiskTier,
    pub risk_classifier: fn(&Value) -> RiskTier,
    pub topics_classifier: fn(&Value) -> &'static [&'static str],
    pub execute: fn(&DesktopRoot, &Value) -> Result<Value, UiError>,
}

/// Structured HTTP response payload for `POST /v1/tools/call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeToolCallOutcome {
    pub ok: bool,
    pub result: Option<Value>,
    pub error: Option<BridgeToolError>,
    pub approval_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeToolError {
    pub code: String,
    pub message: String,
}

pub(crate) fn app_control_resource() -> Resource {
    Resource {
        channel: Channel::Agent,
        id: "memoweave-app-control".into(),
    }
}

pub struct AppControlRegistry;

impl AppControlRegistry {
    /// Returns all 10 cohesive domain tools registered as the single source of truth.
    pub fn all_tools() -> Vec<ToolSpec> {
        let mut tools = Vec::with_capacity(10);
        let ui = ui_domain_tools();
        let kb = kb_domain_tools();
        let ops = ops_domain_tools();
        // Order:
        // 1. memoweave_ui_preferences
        // 2. memoweave_export_knowledge
        // 3. memoweave_kb_query
        // 4. memoweave_kb_manage
        // 5. memoweave_tasks_and_notices
        // 6. memoweave_capture_and_perception
        // 7. memoweave_app_settings
        // 8. memoweave_agent_and_models
        // 9. memoweave_phone_sync
        // 10. memoweave_workspace_navigate
        tools.push(ui[0].clone());
        tools.push(ui[1].clone());
        tools.extend(kb);
        tools.extend(ops);
        tools.push(ui[2].clone());
        tools
    }

    pub fn tool_spec(name: &str) -> Option<ToolSpec> {
        Self::all_tools().into_iter().find(|t| t.name == name)
    }

    /// Computes exact per-`(tool, action)` risk tier, taking live `DesktopRoot` boundaries
    /// (such as managed `exports/` directory containment) into account when available.
    pub fn effective_risk_tier(
        root: Option<&DesktopRoot>,
        tool_name: &str,
        args: &Value,
    ) -> Option<RiskTier> {
        if tool_name == "memoweave_export_knowledge" {
            return Some(risk_export_knowledge_with_root(root, args));
        }
        if tool_name == "memoweave_capture_and_perception" {
            return Some(risk_capture_and_perception_with_root(root, args));
        }
        Self::tool_spec(tool_name).map(|spec| (spec.risk_classifier)(args))
    }

    /// Generates the canonical JSON payload for `GET /v1/tools/list`.
    pub fn list_mcp_tools() -> Value {
        let tools: Vec<Value> = Self::all_tools()
            .into_iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                    "risk_tier": t.default_risk_tier.as_str(),
                })
            })
            .collect();
        json!({
            "schema_version": 1,
            "tools": tools,
        })
    }

    /// Human-readable Chinese reason explaining why an `ApprovalRequired` action needs user confirmation.
    pub fn approval_reason(tool_name: &str, args: &Value) -> String {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("execute");
        match (tool_name, action) {
            ("memoweave_export_knowledge", _) => {
                "导出目标路径位于织记托管 exports/ 目录之外，需由用户显式确认后再写入。".into()
            }
            ("memoweave_capture_and_perception", "start_audio") => {
                "开启麦克风或系统音频采集涉及隐私权限，需由用户显式确认。".into()
            }
            ("memoweave_capture_and_perception", "start_screen") => {
                "开启窗口屏幕采集涉及屏幕内容权限，需由用户显式确认。".into()
            }
            ("memoweave_capture_and_perception", "resume_all") => {
                "恢复已暂停的音频与窗口采集涉及隐私权限，需由用户显式确认。".into()
            }
            ("memoweave_capture_and_perception", "snooze_today") => {
                "取消今日免打扰将立即恢复自动感知采集，需由用户显式确认。".into()
            }
            ("memoweave_capture_and_perception", "update_policy") => {
                "放宽屏蔽名单、扩大窗口采集范围或开启画面视觉分析涉及隐私边界，需由用户显式确认。".into()
            }
            ("memoweave_app_settings", "update_retention") => {
                "修改数据保留周期可能影响历史记录自动过期清理，需由用户显式确认。".into()
            }
            ("memoweave_app_settings", "analyze_folder_for_import") => {
                "扫描本机文件夹内容并生成导入方案涉及读取本地目录，需由用户显式确认。".into()
            }
            ("memoweave_app_settings", "add_watched_folder") => {
                "添加常驻监控工作目录将持续读取该本地文件夹变化，需由用户显式确认。".into()
            }
            ("memoweave_app_settings", "scan_watched_folder") => {
                "执行监控工作目录增量扫描涉及读取本地文件夹内容，需由用户显式确认。".into()
            }
            ("memoweave_app_settings", "set_ergonomics") => {
                "启用开机自动启动会修改系统登录启动项，需由用户显式确认。".into()
            }
            ("memoweave_agent_and_models", "set_local_mcp_enabled") => {
                "开启或关闭持久本机 MCP 桥接服务会暴露/撤销本机控制端点，需由用户显式确认。".into()
            }
            ("memoweave_phone_sync", "start_listener") => {
                "启动手机同步监听会在本机开放局域网同步端口，需由用户显式确认。".into()
            }
            ("memoweave_phone_sync", "create_pair_code") => {
                "生成手机同步配对码将允许新设备与本机建立同步连接，需由用户显式确认。".into()
            }
            ("memoweave_phone_sync", "grant_capture") => {
                "授予手机端采集租约涉及设备感知权限，需由用户显式确认。".into()
            }
            _ => format!("操作 {tool_name}.{action} 属于高风险操作，需由用户显式确认。"),
        }
    }

    /// Human-readable `(title, preview)` for built-in Pi's native approval card.
    pub fn approval_preview(tool_name: &str, args: &Value) -> Option<(String, String)> {
        let _spec = Self::tool_spec(tool_name)?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let title = format!("应用控制确认：{tool_name} ({action})");
        let reason = Self::approval_reason(tool_name, args);
        let args_pretty = serde_json::to_string_pretty(args).unwrap_or_default();
        let preview = format!("{reason}\n\n参数预览：\n{args_pretty}");
        Some((title, preview))
    }

    /// Executes a tool call received over the loopback HTTP bridge (`POST /v1/tools/call`).
    pub fn execute_from_bridge(
        root: &DesktopRoot,
        name: &str,
        arguments: &Value,
        allow_high_risk: bool,
    ) -> BridgeToolCallOutcome {
        let Some(spec) = Self::tool_spec(name) else {
            return BridgeToolCallOutcome {
                ok: false,
                result: None,
                error: Some(BridgeToolError {
                    code: "unknown_tool".into(),
                    message: format!("未知工具：{name}"),
                }),
                approval_required: false,
            };
        };
        if !arguments.is_object() {
            return BridgeToolCallOutcome {
                ok: false,
                result: None,
                error: Some(BridgeToolError {
                    code: "invalid_arguments".into(),
                    message: "工具调用参数必须是 JSON 对象。".into(),
                }),
                approval_required: false,
            };
        }
        let tier = Self::effective_risk_tier(Some(root), name, arguments)
            .unwrap_or(spec.default_risk_tier);
        if tier != RiskTier::ReadOnly && root.is_globally_stopped() {
            return BridgeToolCallOutcome {
                ok: false,
                result: None,
                error: Some(BridgeToolError {
                    code: "global_work_stopped".into(),
                    message: "全局紧急停止已启用，仅允许只读查询。请先恢复工作后再试。".into(),
                }),
                approval_required: false,
            };
        }
        if tier == RiskTier::ApprovalRequired && !allow_high_risk {
            let action = arguments
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let reason = Self::approval_reason(name, arguments);
            return BridgeToolCallOutcome {
                ok: false,
                result: Some(json!({
                    "status": "approval_required",
                    "tool": name,
                    "action": action,
                    "risk_tier": tier.as_str(),
                    "reason": reason,
                    "requires_user_confirmation": true,
                })),
                error: None,
                approval_required: true,
            };
        }
        match (spec.execute)(root, arguments) {
            Ok(result) => {
                let topics = (spec.topics_classifier)(arguments);
                if !topics.is_empty() {
                    root.notify_topics_changed(topics);
                }
                BridgeToolCallOutcome {
                    ok: true,
                    result: Some(result),
                    error: None,
                    approval_required: false,
                }
            }
            Err(err) => BridgeToolCallOutcome {
                ok: false,
                result: None,
                error: Some(BridgeToolError {
                    code: err.code,
                    message: err.message,
                }),
                approval_required: false,
            },
        }
    }

    /// Builds `ToolRegistration`s and dynamic per-action `ToolImpactResolver`s directly from
    /// `AppControlRegistry::all_tools()` for built-in Pi's in-process `ToolBroker`.
    pub fn build_tool_registrations(
        weak_root: Weak<DesktopRoot>,
    ) -> (Vec<ToolRegistration>, Vec<(String, ToolImpactResolver)>) {
        let mut registrations = Vec::with_capacity(10);
        let mut resolvers = Vec::with_capacity(10);
        let resource = app_control_resource();

        for spec in Self::all_tools() {
            let tool_name = spec.name;
            let schema_for_broker = spec.input_schema.clone();
            let req_keys: Vec<String> = spec
                .input_schema
                .get("required")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let allowed_props: Vec<String> = spec
                .input_schema
                .get("properties")
                .and_then(Value::as_object)
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();

            let auth_root = weak_root.clone();
            let exec_root = weak_root.clone();
            let impact_root = weak_root.clone();
            let execute_fn = spec.execute;
            let topics_fn = spec.topics_classifier;

            let registration = ToolRegistration {
                name: tool_name.into(),
                description: spec.description.into(),
                parameters: ParameterKind::Structured {
                    schema: schema_for_broker,
                    validate: Arc::new(move |val| {
                        let Some(obj) = val.as_object() else {
                            return false;
                        };
                        for rk in &req_keys {
                            if !obj.contains_key(rk) {
                                return false;
                            }
                        }
                        if !allowed_props.is_empty() {
                            for k in obj.keys() {
                                if !allowed_props.iter().any(|p| p == k) {
                                    return false;
                                }
                            }
                        }
                        true
                    }),
                },
                impact: spec.default_risk_tier.to_tool_impact(),
                resource: resource.clone(),
                authorize: Arc::new(move |arguments, epochs, _phase| {
                    let Some(root) = auth_root.upgrade() else {
                        return false;
                    };
                    if !root
                        .profile()
                        .policy()
                        .cache_stamp()
                        .is_ok_and(|s| s.epochs == *epochs)
                    {
                        return false;
                    }
                    let tier = Self::effective_risk_tier(Some(&root), tool_name, arguments)
                        .unwrap_or(RiskTier::ApprovalRequired);
                    if tier != RiskTier::ReadOnly && root.is_globally_stopped() {
                        return false;
                    }
                    true
                }),
                execute: Arc::new(move |arguments, live| {
                    if !live() {
                        return Err(ToolError::Denied);
                    }
                    let Some(root) = exec_root.upgrade() else {
                        return Err(ToolError::Unavailable);
                    };
                    let tier = Self::effective_risk_tier(Some(&root), tool_name, arguments)
                        .unwrap_or(RiskTier::ApprovalRequired);
                    if tier != RiskTier::ReadOnly && root.is_globally_stopped() {
                        return Err(ToolError::Denied);
                    }
                    match (execute_fn)(&root, arguments) {
                        Ok(value) => {
                            let topics = (topics_fn)(arguments);
                            if !topics.is_empty() {
                                root.notify_topics_changed(topics);
                            }
                            Ok(value)
                        }
                        Err(err) => Ok(json!({
                            "ok": false,
                            "error": {
                                "code": err.code,
                                "message": err.message,
                            }
                        })),
                    }
                }),
            };

            let resolver: ToolImpactResolver = Arc::new(move |arguments| {
                let root_opt = impact_root.upgrade();
                let tier = Self::effective_risk_tier(root_opt.as_deref(), tool_name, arguments)
                    .unwrap_or(RiskTier::ApprovalRequired);
                tier.to_tool_impact()
            });

            registrations.push(registration);
            resolvers.push((tool_name.into(), resolver));
        }

        (registrations, resolvers)
    }
}
