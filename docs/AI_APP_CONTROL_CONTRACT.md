# MemoWeave AI App Control Contract (`AppControlRegistry`)

> **Status**: Normative Engineering Contract (Round 45A+)  
> **Scope**: All built-in Pi Function Calling tools, per-turn external harness bridges (Codex / Antigravity / Hermes / external Pi), and the opt-in persistent Local MCP Bridge.

---

## 1. Permanent Engineering Rule (Single Source of Truth)

**All existing and future user-facing MemoWeave capabilities MUST be registered ONCE in `crates/app-runtime/src/app_control_registry.rs` (`AppControlRegistry`) so they automatically and identically support:**

1. **In-Process Function Calling** (`ToolBroker` inside built-in Pi via `AppControlRegistry::build_tool_registrations`), AND
2. **Loopback MCP Bridge** (`GET /v1/tools/list` + `POST /v1/tools/call` over `127.0.0.1` for external CLI harnesses and opt-in Local MCP clients).

### Compile-Time Exhaustive Coverage Guard

- `crates/app-runtime/src/app_control_coverage_tests.rs` defines `classify_desktop_action(action: &DesktopAction) -> ActionControlMapping` using an **exhaustive `match action` with ZERO `_ =>` wildcard**.
- Any PR that adds a new `DesktopAction` variant will **fail to compile** until the developer consciously either:
  1. Maps it to an `AppControlRegistry` tool (`ActionControlMapping::CoveredByTool("memoweave_...")`), OR
  2. Explicitly classifies and justifies it as non-AI / human-only security plumbing (`ActionControlMapping::InternalOrNonAi("...")`) — e.g., OAuth interactive browser dances, raw base64 media chunk streaming, emergency stop kill-switch, destructive data-wipe confirmation tokens, or binary self-updaters.
- Automated parity test `fc_tool_broker_and_mcp_http_tools_list_have_100_percent_schema_parity` asserts **100% equality** of tool count, tool names, descriptions, and JSON Schemas (`parameters == inputSchema`) between in-process Function Calling and HTTP MCP `/v1/tools/list`.

---

## 2. Three-Tier Risk Governance (`RiskTier`)

Every `(tool, action)` pair is classified dynamically by `AppControlRegistry::effective_risk_tier(root, tool_name, arguments)`:

| Risk Tier | Wire String | Built-In Pi `ToolImpact` | Emergency Stop (`controls.blocked()`) | Loopback HTTP Bridge (`allow_high_risk = false`) |
| --- | --- | --- | --- | --- |
| `RiskTier::ReadOnly` | `"read_only"` | `ToolImpact::Read` | **Allowed** | Executes directly |
| `RiskTier::ReversibleLocal` | `"reversible_local"` | `ToolImpact::Read` (Core-guarded + undo/previous state + live UI refresh) | **Blocked** (`global_work_stopped`) | Executes directly, emits live UI topics |
| `RiskTier::ApprovalRequired` | `"approval_required"` | `ToolImpact::Execute` (`needs_approval: true` in `RequestApproval` / `AutoApprove`) | **Blocked** (`global_work_stopped`) | **Refused** with `{ ok: false, approval_required: true, result: { status: "approval_required", requires_user_confirmation: true, ... } }` |

### High-Risk Operations (`ApprovalRequired`)

- `memoweave_export_knowledge` with `output_dir` outside managed `<profile_root>/exports/` (or any root-relative, drive-relative, UNC, or symlinked path)
- `memoweave_kb_manage` with `action = "start_deep_weave"` or `"resume_deep_weave"` (LLM-driven cross-document deep weaving — explicit high-token-cost user confirmation)
- `memoweave_capture_and_perception`:
  - `action = "start_audio"`, `"start_screen"`, `"resume_all"`, or `"mic_self_check"`
  - `action = "snooze_today"` with `clear = true`
  - `action = "update_policy"` when relaxing `denied_process_names` / `denied_title_keywords`, widening `watchlist_mode` (e.g., `"all_except_denied"`), or enabling `image_vision_enabled` / `allow_visual_chat_context`
- `memoweave_app_settings`:
  - `action = "update_retention"`, `"analyze_folder_for_import"`, `"add_watched_folder"`, or `"scan_watched_folder"` (never `ReadOnly`; strictly blocked during Emergency Stop)
  - `action = "set_ergonomics"` with `launch_at_login = true`
- `memoweave_agent_and_models` with `action = "set_local_mcp_enabled"`
- `memoweave_phone_sync` with `action = "start_listener"`, `"create_pair_code"`, or `"grant_capture"`

---

## 3. Canonical 10 Cohesive Domain Tools

| # | Tool Name | Actions | Live UI Topics / Events |
| --- | --- | --- | --- |
| 1 | `memoweave_ui_preferences` | `get`, `set` (`font_size_px` 12–22, `font_preset` `small\|standard\|comfortable\|large\|xlarge`, `mode`, `shape`, `primary`, `secondary`) | `&["appearance"]` |
| 2 | `memoweave_export_knowledge` | Scoped/global export (`query_or_project`, `scope: all\|graph\|timeline\|project\|subgraph`, `hops: 1..=2`, `format: markdown\|json\|obsidian_vault`, `archive_mode`, `output_dir`) with fuzzy matching & ambiguity disambiguation | (writes file under `<profile_root>/exports/`) |
| 3 | `memoweave_kb_query` | `search_memory`, `query_kg`, `filter_timeline`, `get_source_slice`, `list_visual_sources`, `build_nodes_chat_context`, `backlinks`, `health_report`, `list_watched_folders`, `list_voice_bookmarks`, `get_node_neighborhood`, `list_open_commitments`, `get_daily_digest`, `estimate_weave_cost`, `get_weave_status`, `list_workstreams`, `list_weave_insights` | (ReadOnly) |
| 4 | `memoweave_kb_manage` | `create_node`, `update_node`, `delete_node`, `batch_delete_nodes`, `create_edge`, `delete_edge`, `merge_nodes`, `batch_group_project`, `reorganize_selection`, `create_timeline_entry`, `update_timeline_entry`, `archive_items`, `unarchive_items`, `suggest_grooming`, `apply_grooming` (`decision: accept\|dismiss\|merge\|supersede`), `undo`, `redo`, `link_mention`, `reassign_audio_project`, `complete_commitment`, `quick_capture_note`, `start_deep_weave` [Approval], `resume_deep_weave` [Approval], `pause_or_cancel_deep_weave`, `resolve_weave_insight` | `&["data"]` / `&["data", "notifications"]` / Tauri event `memoweave-kb-weave-progress` |
| 5 | `memoweave_tasks_and_notices` | `list_tasks`, `list_notices`, `mark_notice_read`, `mark_all_notices_read`, `get_reminder_settings`, `set_reminder_settings` | `&["notifications"]` |
| 6 | `memoweave_capture_and_perception` | `get_status`, `pause_all`, `resume_all` [Approval], `get_policy`, `update_policy` [Approval when relaxing denylist / widening watchlist / enabling vision], `snooze_today` [Approval when `clear: true`], `update_hotwords`, `cleanup_short_noise`, `get_pending_audio_attributions`, `resolve_audio_attribution`, `start_audio` [Approval], `start_screen` [Approval], `audio_live_level`, `mic_self_check` [Approval], `add_voice_bookmark`, `delete_voice_bookmark` | `&["control"]` / `&["data"]` / `&["data", "notifications"]` |
| 7 | `memoweave_app_settings` | `get_owner`, `set_owner`, `get_ergonomics`, `set_ergonomics` [Approval when `launch_at_login: true`], `get_user_profile`, `update_user_profile`, `list_briefings`, `generate_briefing`, `get_retention`, `update_retention` [Approval], `rebuild_semantic_index`, `retry_import_item`, `analyze_folder_for_import` [Approval], `add_watched_folder` [Approval], `remove_watched_folder`, `scan_watched_folder` [Approval] | `&["data"]` / `&["data", "notifications"]` |
| 8 | `memoweave_agent_and_models` | `get_selection`, `list_agents`, `scan_agents`, `get_llm_settings`, `get_usage_telemetry`, `get_agent_budget`, `update_agent_budget`, `reset_agent_budget`, `get_local_mcp_status`, `set_local_mcp_enabled` [Approval] | `&["agent"]` / `&["agent", "control"]` |
| 9 | `memoweave_phone_sync` | `get_status`, `start_listener` [Approval], `stop_listener`, `create_pair_code` [Approval], `grant_capture` [Approval] | `&["control"]` |
| 10 | `memoweave_workspace_navigate` | `navigate` (`page: chat\|timeline\|graph\|people\|settings`, `settings_target` matching `settingsMeta.tsx` `settingsTargets`, `node_id`, `report_id`) | Tauri event `memoweave-workspace-navigate` |

---

## 4. Loopback HTTP Bridge Contract (`127.0.0.1:<ephemeral_port>`)

### Authentication
Every endpoint requires a valid random 64-hex token supplied in either:
- `Authorization: Bearer <token>` (preferred standard header; scheme matched case-insensitively per RFC 7235), OR
- `X-MemoWeave-Token: <token>` (legacy compatibility header).

Missing or invalid tokens return `401 Unauthorized` (`{"error":"unauthorized"}`). Comparison is constant-time.

### Memory Scope & Consent Enforcement
- All memory-scoped tools (`memoweave_kb_query`, `memoweave_kb_manage`, `memoweave_export_knowledge`) MUST strictly check:
  1. `root.profile().memory_allowed(Stage::QueryDisplay)` — returns `memory_disabled` when local work memory is turned off, AND
  2. `RetrievalBridgeConfig.retrieval_scope == UseScope::LongTerm` via `AppControlRegistry::execute_from_bridge_scoped` — returns `memory_scope_not_authorized` when an ephemeral chat bridge runs with `UseScope::RunOnly`, while still reusing the caller's `allowed_source_ids` & `permit_source` bounds.

### `GET /v1/health` (Optional Diagnostics)
- Does **not** consume per-turn call budget.
- Returns non-sensitive bridge health, quota (`calls_used`, `max_calls`, `calls_remaining`), `memory_scope_authorized`, `high_risk_allowed`, `globally_stopped`, and connection concurrency stats (never exposes raw tokens).

### Stdio MCP Resources & Prompts (`workers/execution/memoweave_mcp.py` v2.4.0)
`memoweave_mcp.py` advertises `capabilities.resources` (`resources/list` + `resources/read`) exposing 6 read-only Second Brain URIs:
- `memoweave://status/bridge` — live bridge health & call budget diagnostics
- `memoweave://kb/health` — knowledge base & graph health report
- `memoweave://kb/open-commitments` — open commitments & pending todos
- `memoweave://kb/daily-digest` — today's cross-modal timeline/node/bookmark digest
- `memoweave://kb/weekly-briefing` — 7-day per-project rolled-up timeline, active nodes, open commitments & voice bookmarks (`get_daily_digest`, `days=7`)
- `memoweave://kb/workstream-insights` — AI-woven bi-temporal Workstream Dossiers & active cross-document strategic insights (`list_workstreams` + `list_weave_insights`)

It also advertises `capabilities.prompts` (`prompts/list` + `prompts/get`, server v2.4.0) exposing 6 curated Second Brain workflows:
- `daily_review` (`date?`, `days?` 1–14)
- `commitment_audit` (`project_id?`, `status?`)
- `decision_evolution` (`topic` required)
- `project_briefing` (`project` required, `hops?`)
- `meeting_prep` (`subject` required, `days?` 1–14 — pre-meeting dossier aggregating neighborhood, cross-modal evolutions, open commitments & recent project rollups)
- `strategic_review` (`workstream_id?`, `severity?` — executive synthesis across active Workstreams, hidden dependencies, contradictions, recurring bottlenecks & prioritized next actions)

### Typed Desktop UI IPC Parity (Phase 2–4)
Desktop UI callers invoke the exact same shared policy/consent/merge/undo implementations in `app_control_tools_kb.rs` via typed `DesktopAction` / `DesktopView` pairs (exhaustively mapped in `app_control_coverage_tests.rs`):
- `DesktopAction::KbGetDailyDigest` (`days` 1–14) -> `DesktopView::KbDailyDigest` (mapped to `memoweave_kb_query`; includes canonical `project_rollups` & `voice_bookmark_rollup`)
- `DesktopAction::KbListOpenCommitments` -> `DesktopView::KbOpenCommitments` (mapped to `memoweave_kb_query`)
- `DesktopAction::KbCompleteCommitment` -> `DesktopView::KbCommitmentCompleted` (mapped to `memoweave_kb_manage`, emits `["data"]`)

### `GET /v1/tools/list`
- Does **not** consume per-turn call budget.
- Returns `200 OK`:
  ```json
  {
    "schema_version": 1,
    "tools": [
      {
        "name": "memoweave_ui_preferences",
        "description": "...",
        "inputSchema": { "type": "object", "properties": { ... }, "required": ["action"], "additionalProperties": false },
        "risk_tier": "reversible_local"
      }
    ]
  }
  ```

### `POST /v1/tools/call`
- Request body (max 64 KiB):
  ```json
  {
    "name": "memoweave_ui_preferences",
    "arguments": { "action": "set", "font_size_px": 18 }
  }
  ```
- Response (`200 OK`):
  ```json
  {
    "ok": true,
    "result": { ... },
    "error": null,
    "approval_required": false
  }
  ```
- Approval-required response (`200 OK`):
  ```json
  {
    "ok": false,
    "result": {
      "status": "approval_required",
      "tool": "memoweave_capture_and_perception",
      "action": "start_audio",
      "risk_tier": "approval_required",
      "reason": "开启麦克风或系统音频采集涉及隐私权限，需由用户显式确认。",
      "requires_user_confirmation": true
    },
    "error": null,
    "approval_required": true
  }
  ```
- Legacy retrieval endpoints (`/v1/search_memory`, `/v1/query_kg`, `/v1/filter_timeline`, `/v1/get_source_slice`, `/v1/list_visual_sources`) remain 100% backward-compatible.

### External Harness `read_only` Decoupling
- `CodexExecutionMode::ReadOnly` disables host shell/filesystem tools (`CodexWorkMode::ReadOnly`, host approval callbacks always refuse), while still starting the controlled loopback bridge (`allow_high_risk = false`) so users in read-only chat mode can seamlessly adjust UI preferences, query the KB, manage reversible KB edits, or export scoped knowledge!

---

## 5. Opt-In Persistent Local MCP Bridge (`LocalMcpServer`)

- **Default OFF** (`enabled = false`). Persisted in `<profile_root>/local-mcp-settings.json`.
- Toggled exclusively via `DesktopAction::SetLocalMcpEnabled { enabled }` (classified `ApprovalRequired` for AI callers).
- When enabled, binds strictly to `127.0.0.1:0` and atomically writes `<profile_root>/local-mcp-bridge.json`:
  ```json
  {
    "schema_version": 1,
    "url": "http://127.0.0.1:54321",
    "token": "<64-hex-random-bearer-token>",
    "pid": 12345,
    "version": "0.1.0",
    "profile_dir": "D:\\...\\profile",
    "started_at_ms": 1766620000000,
    "capabilities": ["tools", "resources", "prompts", "health"]
  }
  ```
- `DesktopAction::GetLocalMcpStatus` returns `{ enabled, running, bind_url, discovery_path, token_hint, python_path?, mcp_script_path?, capabilities }` where `token_hint` is masked (`abcd••••wxyz`) — raw Bearer tokens NEVER cross WebView IPC. `python_path` and `mcp_script_path` are live-resolved from the active runtime (Full NSIS `local-runtime/`, Slim hydrated `%LOCALAPPDATA%\MemoWeave\runtimes\local-runtime\`, custom install, or dev `.venv`) with `\\?\` verbatim prefixes stripped.
- External MCP onboarding CLI (`workers/execution/memoweave_mcp.py`):
  - `--doctor`: probes `local-mcp-bridge.json` -> `/v1/health` + `/v1/tools/list` and emits a sanitized JSON diagnostic (`ok`, `server_version="2.4.0"`, `tool_count`, `resource_count=6`, `prompt_count=6`, never printing raw Bearer token).
  - `--print-config {json,codex,claude-code,hermes}`: outputs ready-to-paste client snippets always passing `-B` and `PYTHONDONTWRITEBYTECODE=1` to preserve zero-`.pyc` integrity.
- Disabled state and `DesktopRoot::drop` stop the listener immediately and delete `local-mcp-bridge.json`.
