"""Zero-dependency stdio MCP server exposing MemoWeave's loopback AppControl & KB bridge.

Supports two connection modes:
1. Ephemeral per-turn mode (default): uses MEMOWEAVE_RETRIEVAL_URL + MEMOWEAVE_RETRIEVAL_TOKEN.
2. External Local-Instance mode (--local-instance / --local / --discovery-file / MEMOWEAVE_LOCAL_MCP_FILE,
   or automatic fallback when MEMOWEAVE_RETRIEVAL_URL is unset): dynamically reloads
   local-mcp-bridge.json on every request so restarts with new port/token reconnect seamlessly.
"""
import argparse
import json
import os
from pathlib import Path
import socket
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
_PROTOCOL_VERSION = '2024-11-05'
_SERVER_VERSION = '2.4.0'
_MAX_LEGACY_BODY_BYTES = 16384
_MAX_UNIFIED_BODY_BYTES = 65536
_MAX_RESPONSE_BYTES = 524288
_LIST_TIMEOUT_SECS = 8.0
_CALL_TIMEOUT_SECS = 20.0

_LOCAL_MCP_HINT = (
    '织记「本地 MCP 控制服务」未启用或未运行。'
    '请在织记客户端「设置 → 进阶与开发者选项 → 开发者与外接集成」中开启「本地 MCP 控制服务」后重试。'
)

MCP_RESOURCES = [
    {
        'uri': 'memoweave://status/bridge',
        'name': '织记本地 MCP 桥接健康与配额',
        'description': '只读查看本地控制桥接运行状态、权限边界与当前剩余调用配额（不含敏感令牌）。',
        'mimeType': 'application/json',
    },
    {
        'uri': 'memoweave://kb/health',
        'name': '织记知识库健康报告',
        'description': '只读查看知识图谱节点/边规模、孤立节点与索引健康摘要。',
        'mimeType': 'application/json',
    },
    {
        'uri': 'memoweave://kb/open-commitments',
        'name': '织记未完成待办与承诺清单',
        'description': '只读获取当前所有未完成待办、逾期项及关联项目。',
        'mimeType': 'application/json',
    },
    {
        'uri': 'memoweave://kb/daily-digest',
        'name': '织记今日工作与记忆摘要',
        'description': '只读获取今日时间线动态、活跃知识节点、语音重点标记及未完成待办汇总。',
        'mimeType': 'application/json',
    },
    {
        'uri': 'memoweave://kb/weekly-briefing',
        'name': '织记近 7 日项目与工作周报',
        'description': '只读获取近 7 日按项目聚合的时间线进展、活跃知识节点、未完成待办与语音重点标记汇总。',
        'mimeType': 'application/json',
    },
    {
        'uri': 'memoweave://kb/workstream-insights',
        'name': '织记工作脉络与战略行动洞察',
        'description': '只读获取 AI 深度梳理生成的工作脉络档案及跨文档行动洞察（隐性依赖、决策冲突、反复卡点与优先行动建议）。',
        'mimeType': 'application/json',
    },
]

MCP_PROMPTS = [
    {
        'name': 'daily_review',
        'description': '基于织记工作摘要、活跃知识节点、语音重点标记与待办清单生成结构化复盘。',
        'arguments': [
            {'name': 'date', 'description': '可选锚点日期 YYYY-MM-DD（默认今日）', 'required': False},
            {'name': 'days', 'description': '可选回看天数 1-14（默认 1）', 'required': False},
        ],
    },
    {
        'name': 'commitment_audit',
        'description': '梳理织记中所有未完成承诺与待办事项、标出逾期风险并给出跟进建议。',
        'arguments': [
            {'name': 'project_id', 'description': '可选项目节点 ID', 'required': False},
            {'name': 'status', 'description': '可选状态筛选 open/done/all（默认 open）', 'required': False},
        ],
    },
    {
        'name': 'decision_evolution',
        'description': '围绕指定主题或项目回溯决策演进脉络、方案变更与跨模态依据（语音/屏幕/文档）。',
        'arguments': [
            {'name': 'topic', 'description': '要追踪决策变化的主题、项目或人物名称', 'required': True},
        ],
    },
    {
        'name': 'project_briefing',
        'description': '基于知识图谱 1-2 跳邻域、关联时间线与证据引用生成结构化项目简报。',
        'arguments': [
            {'name': 'project', 'description': '项目名称或知识图谱节点 ID', 'required': True},
            {'name': 'hops', 'description': '知识图谱邻域展开跳数 1-2（默认 2）', 'required': False},
        ],
    },
    {
        'name': 'meeting_prep',
        'description': '会前准备简报：整合参会人或项目近 14 日进展、历史决议脉络、未完成承诺与语音重点标记，生成一页式会前背景资料。',
        'arguments': [
            {'name': 'subject', 'description': '会议关联的项目、人物或核心议题名称', 'required': True},
            {'name': 'days', 'description': '可选回看天数 1-14（默认 14）', 'required': False},
        ],
    },
    {
        'name': 'strategic_review',
        'description': '战略脉络复盘：基于织记深度编织生成的工作脉络档案、跨脉络隐性依赖、口径冲突与反复卡点，生成可执行的高杠杆行动优先级清单。',
        'arguments': [
            {'name': 'workstream_id', 'description': '可选指定工作脉络 ID（留空则覆盖全部活跃脉络）', 'required': False},
            {'name': 'severity', 'description': '可选关注级别 high/medium/low/all（默认 all）', 'required': False},
        ],
    },
]

_TOOL_ENDPOINTS = {
    'memoweave_search_memory': '/v1/search_memory',
    'memoweave_query_kg': '/v1/query_kg',
    'memoweave_filter_timeline': '/v1/filter_timeline',
    'memoweave_get_source_slice': '/v1/get_source_slice',
    'memoweave_list_visual_sources': '/v1/list_visual_sources',
}

LEGACY_TOOLS = [
    {
        'name': 'memoweave_search_memory',
        'description': 'Search authorized local MemoWeave memory sources and snippets (read-only). Each hit carries work_date & recency_status; recency queries also return current_date & temporal_guidance.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'query': {'type': 'string', 'description': 'Search query text'},
                'limit': {'type': 'integer', 'minimum': 1, 'maximum': 12},
                'source_kind': {'type': 'string', 'description': 'Optional source kind filter'},
            },
            'required': ['query'],
            'additionalProperties': False,
        },
    },
    {
        'name': 'memoweave_query_kg',
        'description': 'Query MemoWeave knowledge graph nodes, aliases, and up to 2-hop relations (read-only). Nodes include work_date & recency_status; recency queries include current_date & temporal_guidance.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'query': {'type': 'string', 'description': 'Entity, project, person, or topic query'},
                'hops': {'type': 'integer', 'minimum': 1, 'maximum': 2},
                'limit': {'type': 'integer', 'minimum': 1, 'maximum': 10},
            },
            'required': ['query'],
            'additionalProperties': False,
        },
    },
    {
        'name': 'memoweave_filter_timeline',
        'description': 'Filter authorized timeline records by date range (YYYY-MM-DD), keyword, or source kind.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'date_from': {'type': 'string', 'description': 'Inclusive start date YYYY-MM-DD'},
                'date_to': {'type': 'string', 'description': 'Inclusive end date YYYY-MM-DD'},
                'query': {'type': 'string', 'description': 'Optional keyword filter'},
                'source_kind': {'type': 'string', 'description': 'Optional source kind filter'},
                'limit': {'type': 'integer', 'minimum': 1, 'maximum': 12},
            },
            'additionalProperties': False,
        },
    },
    {
        'name': 'memoweave_get_source_slice',
        'description': 'Read a bounded text slice (<=3000 chars) of an authorized source_id.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'source_id': {'type': 'string', 'description': 'Opaque authorized source_id'},
                'offset_chars': {'type': 'integer', 'minimum': 0},
                'max_chars': {'type': 'integer', 'minimum': 1, 'maximum': 3000},
            },
            'required': ['source_id'],
            'additionalProperties': False,
        },
    },
    {
        'name': 'memoweave_list_visual_sources',
        'description': 'List opt-in authorized visual/keyframe image attachments with ephemeral read-only paths (returns enabled:false when disabled).',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'query': {'type': 'string', 'description': 'Optional keyword filter for visual sources'},
                'limit': {'type': 'integer', 'minimum': 1, 'maximum': 3},
            },
            'additionalProperties': False,
        },
    },
]

# Backward-compatible export for callers importing memoweave_mcp.TOOLS directly.
TOOLS = LEGACY_TOOLS

# Maps (url, token) -> bool indicating whether the bridge supports unified /v1/tools/list + /v1/tools/call.
_UNIFIED_CAP_CACHE = {}


def _set_unified_cap(url, token, supported):
    if len(_UNIFIED_CAP_CACHE) >= 8:
        _UNIFIED_CAP_CACHE.clear()
    _UNIFIED_CAP_CACHE[(url, token)] = bool(supported)


def _is_valid_loopback_url(url):
    if not isinstance(url, str):
        return False
    raw = url.strip()
    if not raw.startswith('http://127.0.0.1:'):
        return False
    try:
        parsed = urllib.parse.urlsplit(raw)
    except ValueError:
        return False
    if parsed.scheme != 'http' or parsed.hostname != '127.0.0.1':
        return False
    if parsed.username or parsed.password or parsed.query or parsed.fragment:
        return False
    try:
        port = parsed.port
    except ValueError:
        return False
    return isinstance(port, int) and 1 <= port <= 65535


def default_discovery_path():
    if os.name == 'nt':
        local = (os.environ.get('LOCALAPPDATA') or '').strip()
        if local:
            return Path(local) / 'MemoWeave' / 'profiles' / 'default' / 'local-mcp-bridge.json'
        prof = (os.environ.get('USERPROFILE') or '').strip()
        if prof:
            return Path(prof) / 'AppData' / 'Local' / 'MemoWeave' / 'profiles' / 'default' / 'local-mcp-bridge.json'
    home = (os.environ.get('HOME') or os.environ.get('USERPROFILE') or '').strip()
    if home:
        return Path(home) / '.local' / 'share' / 'MemoWeave' / 'profiles' / 'default' / 'local-mcp-bridge.json'
    return None


def _load_discovery_target(path):
    if path is None:
        return None, None, 'local', 'local_mcp_not_running', _LOCAL_MCP_HINT
    try:
        p = Path(path)
        if not p.is_file() or p.stat().st_size > 65536:
            return None, None, 'local', 'local_mcp_not_running', _LOCAL_MCP_HINT
        data = json.loads(p.read_text(encoding='utf8'))
    except (OSError, ValueError):
        return None, None, 'local', 'local_mcp_not_running', _LOCAL_MCP_HINT
    if not isinstance(data, dict):
        return None, None, 'local', 'local_mcp_invalid_discovery', _LOCAL_MCP_HINT
    url = str(data.get('url') or '').strip().rstrip('/')
    token = str(data.get('token') or '').strip()
    if not _is_valid_loopback_url(url) or not token:
        return None, None, 'local', 'local_mcp_invalid_discovery', _LOCAL_MCP_HINT
    return url, token, 'local', None, None


def resolve_bridge_target(*, local_instance=False, discovery_file=None):
    """Resolve (url, token, mode, err_code, err_message) fresh on every call."""
    explicit_disc = (str(discovery_file).strip() if discovery_file else '') or None
    if local_instance or explicit_disc:
        path = Path(explicit_disc) if explicit_disc else default_discovery_path()
        return _load_discovery_target(path)
    env_url = (os.environ.get('MEMOWEAVE_RETRIEVAL_URL') or '').strip().rstrip('/')
    env_tok = (os.environ.get('MEMOWEAVE_RETRIEVAL_TOKEN') or '').strip()
    if env_url or env_tok:
        if not _is_valid_loopback_url(env_url) or not env_tok:
            return None, None, 'ephemeral', 'retrieval_bridge_unconfigured', '织记回环控制桥接未配置或令牌无效。'
        return env_url, env_tok, 'ephemeral', None, None
    env_disc = (os.environ.get('MEMOWEAVE_LOCAL_MCP_FILE') or '').strip()
    if env_disc:
        return _load_discovery_target(Path(env_disc))
    default_path = default_discovery_path()
    if default_path is not None and default_path.is_file():
        return _load_discovery_target(default_path)
    return None, None, 'local', 'local_mcp_not_running', _LOCAL_MCP_HINT


def _auth_headers(token, *, include_json_content_type=False):
    headers = {
        'Authorization': f'Bearer {token}',
        'X-MemoWeave-Token': token,
    }
    if include_json_content_type:
        headers['Content-Type'] = 'application/json'
    return headers


def _normalize_mcp_tool(entry):
    if not isinstance(entry, dict):
        return None
    name = str(entry.get('name') or '').strip()
    if not name:
        return None
    schema = entry.get('inputSchema')
    if not isinstance(schema, dict):
        schema = entry.get('input_schema')
    if not isinstance(schema, dict):
        schema = {'type': 'object', 'properties': {}}
    return {
        'name': name,
        'description': str(entry.get('description') or ''),
        'inputSchema': schema,
    }


def _fetch_tools_list(*, local_instance=False, discovery_file=None):
    url, token, mode, err_code, err_msg = resolve_bridge_target(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    if not url or not token:
        return None, err_code or 'local_mcp_not_running', err_msg or _LOCAL_MCP_HINT
    req = urllib.request.Request(
        url + '/v1/tools/list',
        headers=_auth_headers(token),
        method='GET',
    )
    try:
        with _OPENER.open(req, timeout=_LIST_TIMEOUT_SECS) as resp:
            raw = resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')
            data = json.loads(raw)
            raw_tools = data.get('tools') if isinstance(data, dict) else None
            if not isinstance(raw_tools, list):
                return None, 'invalid_tools_catalog', '织记桥接返回的工具目录格式无效。'
            tools = [t for t in (_normalize_mcp_tool(item) for item in raw_tools) if t is not None]
            _set_unified_cap(url, token, True)
            return tools, None, None
    except urllib.error.HTTPError as exc:
        if exc.code in (404, 405, 501):
            _set_unified_cap(url, token, False)
            return list(LEGACY_TOOLS), None, None
        raw = exc.read(4096).decode('utf8', errors='replace').strip()
        if exc.code == 401:
            msg = _LOCAL_MCP_HINT if mode == 'local' else '织记桥接鉴权失败，令牌已失效或已轮换。'
            return None, 'unauthorized', msg
        return None, f'http_{exc.code}', raw or f'HTTP {exc.code}'
    except (OSError, ValueError):
        if mode == 'local':
            return None, 'local_mcp_not_running', _LOCAL_MCP_HINT
        return None, 'bridge_unreachable', '无法连接到织记本地桥接服务。'


def _format_approval_required(tool_name, parsed):
    res_obj = parsed.get('result') if isinstance(parsed.get('result'), dict) else {}
    reason = str(res_obj.get('reason') or '').strip()
    guidance = (
        '此操作属于高风险权限控制，需要用户在织记（MemoWeave）客户端中显式确认后才能执行。'
        + (f'原因：{reason} ' if reason else '')
        + '请如实告知用户并引导其在织记中手动确认，切勿盲目重试。'
    )
    payload = {
        'ok': False,
        'approval_required': True,
        'requires_user_confirmation': True,
        'tool': str(res_obj.get('tool') or tool_name),
        'action': res_obj.get('action'),
        'risk_tier': str(res_obj.get('risk_tier') or 'approval_required'),
        'reason': reason,
        'guidance': guidance,
        'result': res_obj,
    }
    return json.dumps(payload, ensure_ascii=False), False


def _call_legacy_endpoint(url, token, endpoint, arguments):
    body = json.dumps(arguments if isinstance(arguments, dict) else {}, ensure_ascii=False).encode('utf8')
    if len(body) > _MAX_LEGACY_BODY_BYTES:
        return json.dumps({'ok': False, 'error': 'payload_too_large'}, ensure_ascii=False), True
    req = urllib.request.Request(
        url + endpoint,
        data=body,
        headers=_auth_headers(token, include_json_content_type=True),
        method='POST',
    )
    try:
        with _OPENER.open(req, timeout=_CALL_TIMEOUT_SECS) as resp:
            text = resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')
            return text, False
    except urllib.error.HTTPError as exc:
        raw = exc.read(4096).decode('utf8', errors='replace')
        return (raw if raw.strip() else json.dumps({'error': f'http_{exc.code}'})), True
    except (OSError, ValueError):
        return json.dumps({'error': 'bridge_unreachable'}, ensure_ascii=False), True


def _call_bridge(endpoint, arguments):
    """Backward-compatible legacy bridge caller."""
    url, token, _mode, err_code, _err_msg = resolve_bridge_target()
    if not url or not token:
        return json.dumps({'error': err_code or 'retrieval_bridge_unconfigured'}, ensure_ascii=False), True
    return _call_legacy_endpoint(url, token, endpoint, arguments)


def _format_bridge_http_error(status_code, raw_text, *, mode='ephemeral', elapsed_ms=0):
    parsed = None
    if raw_text:
        try:
            obj = json.loads(raw_text)
            if isinstance(obj, dict):
                parsed = obj
        except ValueError:
            parsed = None
    if status_code == 429:
        return json.dumps(
            {
                'ok': False,
                'retryable': False,
                'elapsed_ms': elapsed_ms,
                'error': {
                    'code': 'call_limit_exceeded',
                    'message': '本轮工具调用次数已达上限，请直接基于已获取的记忆与结果回答用户，切勿继续重试。',
                    'calls_remaining': 0,
                },
            },
            ensure_ascii=False,
        )
    if status_code == 403:
        code = (
            (parsed.get('error', {}).get('code') if isinstance(parsed.get('error'), dict) else parsed.get('error'))
            if isinstance(parsed, dict)
            else None
        ) or 'forbidden'
        if code == 'memory_scope_not_authorized':
            msg = '当前对话未授权读取或修改长期工作记忆，请勿重复调用知识库工具。'
        else:
            msg = '织记本地桥接拒绝了本次请求（安全边界校验未通过）。'
        return json.dumps(
            {
                'ok': False,
                'retryable': False,
                'elapsed_ms': elapsed_ms,
                'error': {'code': str(code), 'message': msg},
            },
            ensure_ascii=False,
        )
    if status_code == 401:
        msg = _LOCAL_MCP_HINT if mode == 'local' else '织记桥接鉴权失败，令牌已失效或已轮换。'
        return json.dumps(
            {
                'ok': False,
                'retryable': mode == 'local',
                'elapsed_ms': elapsed_ms,
                'error': {'code': 'unauthorized', 'message': msg},
            },
            ensure_ascii=False,
        )
    if status_code == 413:
        return json.dumps(
            {
                'ok': False,
                'retryable': False,
                'elapsed_ms': elapsed_ms,
                'error': {'code': 'payload_too_large', 'message': '工具调用参数体积超出上限，请精简参数后重试。'},
            },
            ensure_ascii=False,
        )
    if status_code == 408:
        return json.dumps(
            {
                'ok': False,
                'retryable': True,
                'elapsed_ms': elapsed_ms,
                'error': {'code': 'request_timeout', 'message': '织记本地桥接处理超时，可稍后重试一次。'},
            },
            ensure_ascii=False,
        )
    if raw_text:
        return raw_text
    return json.dumps(
        {
            'ok': False,
            'retryable': status_code >= 500,
            'elapsed_ms': elapsed_ms,
            'error': {'code': f'http_{status_code}', 'message': f'织记桥接返回 HTTP {status_code}。'},
        },
        ensure_ascii=False,
    )


def _fetch_bridge_health(*, local_instance=False, discovery_file=None):
    url, token, mode, err_code, err_msg = resolve_bridge_target(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    if not url or not token:
        return json.dumps(
            {
                'ok': False,
                'mode': mode,
                'error': {'code': err_code or 'local_mcp_not_running', 'message': err_msg or _LOCAL_MCP_HINT},
            },
            ensure_ascii=False,
        ), True
    req = urllib.request.Request(
        url + '/v1/health',
        headers=_auth_headers(token),
        method='GET',
    )
    try:
        with _OPENER.open(req, timeout=_LIST_TIMEOUT_SECS) as resp:
            raw = resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')
            return raw, False
    except urllib.error.HTTPError as exc:
        if exc.code in (404, 405, 501):
            # Older bridge without /v1/health: synthesize safe status via memoweave_agent_and_models
            text, is_err = _call_tool(
                'memoweave_agent_and_models',
                {'action': 'get_local_mcp_status'},
                local_instance=local_instance,
                discovery_file=discovery_file,
            )
            return text, is_err
        raw = exc.read(4096).decode('utf8', errors='replace').strip()
        return _format_bridge_http_error(exc.code, raw, mode=mode), True
    except (OSError, ValueError):
        return json.dumps(
            {
                'ok': False,
                'mode': mode,
                'error': {
                    'code': 'local_mcp_not_running' if mode == 'local' else 'bridge_unreachable',
                    'message': _LOCAL_MCP_HINT if mode == 'local' else '无法连接到织记本地桥接服务。',
                },
            },
            ensure_ascii=False,
        ), True


def _read_resource(uri, *, local_instance=False, discovery_file=None):
    target = str(uri or '').strip()
    if target == 'memoweave://status/bridge':
        text, _is_err = _fetch_bridge_health(
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        return {'contents': [{'uri': target, 'mimeType': 'application/json', 'text': text}]}, None
    if target == 'memoweave://kb/workstream-insights':
        ws_raw, _ = _call_tool(
            'memoweave_kb_query',
            {'action': 'list_workstreams', 'include_archived': False, 'limit': 24},
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        ins_raw, _ = _call_tool(
            'memoweave_kb_query',
            {'action': 'list_weave_insights', 'status': 'active', 'limit': 30},
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        try:
            ws_obj = json.loads(ws_raw)
        except ValueError:
            ws_obj = {'raw': ws_raw}
        try:
            ins_obj = json.loads(ins_raw)
        except ValueError:
            ins_obj = {'raw': ins_raw}
        combined = json.dumps(
            {'workstreams': ws_obj, 'insights': ins_obj},
            ensure_ascii=False,
        )
        return {'contents': [{'uri': target, 'mimeType': 'application/json', 'text': combined}]}, None
    kb_map = {
        'memoweave://kb/health': {'action': 'health_report'},
        'memoweave://kb/open-commitments': {'action': 'list_open_commitments', 'status': 'open', 'limit': 30},
        'memoweave://kb/daily-digest': {'action': 'get_daily_digest', 'days': 1, 'limit': 25},
        'memoweave://kb/weekly-briefing': {'action': 'get_daily_digest', 'days': 7, 'limit': 30},
    }
    if target in kb_map:
        text, _is_err = _call_tool(
            'memoweave_kb_query',
            kb_map[target],
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        return {'contents': [{'uri': target, 'mimeType': 'application/json', 'text': text}]}, None
    return None, {'code': -32002, 'message': f'未知资源 URI：{target}'}


def _call_tool(name, arguments, *, local_instance=False, discovery_file=None):
    tool_name = str(name or '').strip()
    if not tool_name:
        return json.dumps({'ok': False, 'error': {'code': 'unknown_tool', 'message': '缺少工具名称。'}}, ensure_ascii=False), True
    url, token, mode, err_code, err_msg = resolve_bridge_target(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    if not url or not token:
        return json.dumps(
            {'ok': False, 'error': {'code': err_code or 'local_mcp_not_running', 'message': err_msg or _LOCAL_MCP_HINT}},
            ensure_ascii=False,
        ), True

    args_obj = arguments if isinstance(arguments, dict) else {}
    cap = _UNIFIED_CAP_CACHE.get((url, token))
    if cap is False:
        endpoint = _TOOL_ENDPOINTS.get(tool_name)
        if not endpoint:
            return json.dumps({'error': 'unknown_tool'}, ensure_ascii=False), True
        return _call_legacy_endpoint(url, token, endpoint, args_obj)

    body = json.dumps({'name': tool_name, 'arguments': args_obj}, ensure_ascii=False).encode('utf8')
    if len(body) > _MAX_UNIFIED_BODY_BYTES:
        return json.dumps(
            {'ok': False, 'retryable': False, 'error': {'code': 'payload_too_large', 'message': '工具调用参数超过 64 KiB 限制。'}},
            ensure_ascii=False,
        ), True
    req = urllib.request.Request(
        url + '/v1/tools/call',
        data=body,
        headers=_auth_headers(token, include_json_content_type=True),
        method='POST',
    )
    started = time.perf_counter()
    try:
        with _OPENER.open(req, timeout=_CALL_TIMEOUT_SECS) as resp:
            text = resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')
    except urllib.error.HTTPError as exc:
        elapsed_ms = int((time.perf_counter() - started) * 1000)
        if exc.code == 404:
            _set_unified_cap(url, token, False)
            endpoint = _TOOL_ENDPOINTS.get(tool_name)
            if endpoint:
                return _call_legacy_endpoint(url, token, endpoint, args_obj)
            return json.dumps({'error': 'unknown_tool'}, ensure_ascii=False), True
        raw = exc.read(8192).decode('utf8', errors='replace').strip()
        return _format_bridge_http_error(exc.code, raw, mode=mode, elapsed_ms=elapsed_ms), True
    except (TimeoutError, socket.timeout):
        elapsed_ms = int((time.perf_counter() - started) * 1000)
        return json.dumps(
            {
                'ok': False,
                'retryable': True,
                'elapsed_ms': elapsed_ms,
                'error': {'code': 'bridge_timeout', 'message': '织记本地桥接响应超时，可稍后重试一次。'},
            },
            ensure_ascii=False,
        ), True
    except (OSError, ValueError) as exc:
        elapsed_ms = int((time.perf_counter() - started) * 1000)
        if isinstance(getattr(exc, 'reason', None), (TimeoutError, socket.timeout)):
            return json.dumps(
                {
                    'ok': False,
                    'retryable': True,
                    'elapsed_ms': elapsed_ms,
                    'error': {'code': 'bridge_timeout', 'message': '织记本地桥接响应超时，可稍后重试一次。'},
                },
                ensure_ascii=False,
            ), True
        if mode == 'local':
            return json.dumps(
                {'ok': False, 'retryable': True, 'elapsed_ms': elapsed_ms, 'error': {'code': 'local_mcp_not_running', 'message': _LOCAL_MCP_HINT}},
                ensure_ascii=False,
            ), True
        return json.dumps(
            {'ok': False, 'retryable': True, 'elapsed_ms': elapsed_ms, 'error': {'code': 'bridge_unreachable', 'message': '无法连接到织记本地桥接服务。'}},
            ensure_ascii=False,
        ), True

    try:
        parsed = json.loads(text)
    except ValueError:
        return text, False
    if isinstance(parsed, dict):
        if parsed.get('approval_required') is True:
            return _format_approval_required(tool_name, parsed)
        if parsed.get('ok') is False:
            return json.dumps(parsed, ensure_ascii=False), True
        if parsed.get('ok') is True:
            return json.dumps(parsed, ensure_ascii=False), False
    return text, False


def _build_temporal_text_block(raw_text):
    """Build a concise human-readable temporal summary block when the bridge
    returns temporal_guidance or items/nodes annotated with work_date/recency_status.
    Keeps content[0]['text'] untouched as strict JSON for backwards compatibility.
    """
    try:
        parsed = json.loads(raw_text)
    except (TypeError, ValueError):
        return None
    if not isinstance(parsed, dict):
        return None
    payload = parsed.get('result') if isinstance(parsed.get('result'), dict) else parsed
    if not isinstance(payload, dict):
        return None
    current_date = payload.get('current_date')
    guidance = payload.get('temporal_guidance')
    lines = []
    if current_date or guidance:
        if current_date:
            lines.append(f'当前日期：{current_date}')
        if guidance:
            lines.append(f'时间归属说明：{guidance}')
    nodes = payload.get('nodes')
    if isinstance(nodes, list):
        node_lines = []
        for n in nodes[:10]:
            if not isinstance(n, dict):
                continue
            wd = n.get('work_date')
            rs = n.get('recency_status')
            if wd or rs:
                title = str(n.get('title') or n.get('label') or n.get('id') or '')
                tag_parts = [p for p in (wd, rs) if p]
                node_lines.append(f'- {title} [{" | ".join(tag_parts)}]')
        if node_lines:
            lines.append('图谱节点时间标注：')
            lines.extend(node_lines)
    items = payload.get('items')
    if isinstance(items, list):
        item_lines = []
        for it in items[:10]:
            if not isinstance(it, dict):
                continue
            wd = it.get('work_date')
            rs = it.get('recency_status')
            if wd or rs:
                lbl = str(it.get('label') or it.get('title') or it.get('source_id') or '')
                tag_parts = [p for p in (wd, rs) if p]
                item_lines.append(f'- {lbl} [{" | ".join(tag_parts)}]')
        if item_lines:
            lines.append('记忆条目时间标注：')
            lines.extend(item_lines)
    commitments = payload.get('commitments')
    if isinstance(commitments, list) and commitments:
        c_lines = []
        for c in commitments[:10]:
            if not isinstance(c, dict):
                continue
            title = str(c.get('title') or c.get('id') or '').strip()
            dt = str(c.get('occurred_date') or c.get('due_display') or '').strip()
            tag = '已逾期' if c.get('overdue') else str(c.get('todo_status') or 'open')
            meta = ' | '.join(p for p in (dt, tag) if p)
            c_lines.append(f'- {title}' + (f' [{meta}]' if meta else ''))
        if c_lines:
            lines.append('待办与承诺清单：')
            lines.extend(c_lines)
    focal = payload.get('focal_node')
    if isinstance(focal, dict):
        f_title = str(focal.get('title') or focal.get('id') or '')
        n_cnt = len(payload.get('neighbors') or [])
        t_cnt = len(payload.get('linked_timeline') or [])
        c_cnt = len(payload.get('citations') or [])
        lines.append(f'知识邻域：{f_title}（关联 {n_cnt} 个节点，{t_cnt} 条时间线，{c_cnt} 条证据引用）')
    stats = payload.get('stats')
    if isinstance(stats, dict) and payload.get('date_from') and payload.get('date_to'):
        lines.append(
            f'工作摘要（{payload["date_from"]}~{payload["date_to"]}）：'
            f'时间线 {stats.get("timeline_count", 0)} 条，活跃节点 {stats.get("active_node_count", 0)} 个，'
            f'未完成待办 {stats.get("open_commitment_count", 0)} 项，语音标记 {stats.get("voice_bookmark_count", 0)} 条'
        )
    rollups = payload.get('project_rollups')
    if isinstance(rollups, list) and rollups:
        r_lines = []
        for r in rollups[:8]:
            if not isinstance(r, dict):
                continue
            ptitle = str(r.get('project_title') or r.get('project_id') or '未归属项目').strip()
            r_lines.append(
                f'- {ptitle}：动态 {r.get("timeline_count", 0)} 条，'
                f'待办 {r.get("open_commitment_count", 0)} 项（逾期 {r.get("overdue_commitment_count", 0)}），'
                f'语音重点 {r.get("voice_bookmark_count", 0)} 条'
            )
        if r_lines:
            lines.append('按项目汇总：')
            lines.extend(r_lines)
    if not lines:
        return None
    return '\n'.join(lines)


def _clean_prompt_arg(raw, max_len=256):
    if raw is None:
        return ''
    s = ''.join(ch for ch in str(raw) if ch == ' ' or not (ord(ch) < 32 or ord(ch) == 127))
    return s.strip()[:max_len]


def _get_prompt(name, arguments):
    prompt_name = str(name or '').strip()
    args = arguments if isinstance(arguments, dict) else {}
    meta = next((p for p in MCP_PROMPTS if p['name'] == prompt_name), None)
    if meta is None:
        return None, {'code': -32602, 'message': f'Unknown prompt: {prompt_name}'}

    if prompt_name == 'daily_review':
        date_arg = _clean_prompt_arg(args.get('date'), 16)
        raw_days = args.get('days')
        try:
            days_val = max(1, min(14, int(raw_days))) if raw_days not in (None, '') else 1
        except (TypeError, ValueError):
            days_val = 1
        date_hint = f'date="{date_arg}"、' if date_arg else ''
        text = (
            f'请先调用 memoweave_kb_query（action="get_daily_digest"，{date_hint}days={days_val}）'
            '和 memoweave_kb_query（action="list_open_commitments"，status="open"），'
            '基于真实返回的数据（含按项目汇总 project_rollups 与语音重点分类 voice_bookmark_rollup）生成结构化工作复盘：\n'
            '1. 核心进展与关键事件（按语音/屏幕/文档/手记标注真实发生日期 work_date，切勿把历史阶段归档当成今日进行中工作）；\n'
            '2. 活跃项目与关键知识节点变化；\n'
            '3. 待跟进承诺与逾期提醒（逐条引用真实标题/日期，零臆造）；\n'
            '4. 明日优先行动建议。'
        )
    elif prompt_name == 'commitment_audit':
        project_id = _clean_prompt_arg(args.get('project_id'), 128)
        status = _clean_prompt_arg(args.get('status'), 16).lower() or 'open'
        if status not in ('open', 'done', 'all'):
            status = 'open'
        proj_hint = f'、project_id="{project_id}"' if project_id else ''
        text = (
            f'请调用 memoweave_kb_query（action="list_open_commitments"，status="{status}"{proj_hint}）'
            '梳理承诺与待办事项：\n'
            '1. 优先列出已逾期（overdue=true）条目并说明影响；\n'
            '2. 按项目归类其余待办与跟进人/时间线索；\n'
            '3. 仅基于工具返回结果输出，如用户确认完成某项，可再调用 memoweave_kb_manage（action="complete_commitment"）更新状态。'
        )
    elif prompt_name == 'decision_evolution':
        topic = _clean_prompt_arg(args.get('topic'), 160)
        if not topic:
            return None, {'code': -32602, 'message': 'Prompt "decision_evolution" requires non-empty argument "topic".'}
        text = (
            f'请围绕主题「{topic}」依次调用：\n'
            f'1. memoweave_kb_query（action="query_kg"，query="{topic}"，hops=2）获取关联节点、跨模态依据与决议演进；\n'
            f'2. memoweave_kb_query（action="get_node_neighborhood"，query="{topic}"，hops=2，include_timeline=true）核对关联时间线与证据引用。\n'
            '请按时间先后梳理「原定方案 -> 变更/争议 -> 最新结论」，每条结论必须附带真实日期与来源类型（语音/屏幕/文档），明确区分已失效的历史方案与当前生效决议。'
        )
    elif prompt_name == 'project_briefing':
        project = _clean_prompt_arg(args.get('project'), 160)
        if not project:
            return None, {'code': -32602, 'message': 'Prompt "project_briefing" requires non-empty argument "project".'}
        raw_hops = args.get('hops')
        try:
            hops_val = max(1, min(2, int(raw_hops))) if raw_hops not in (None, '') else 2
        except (TypeError, ValueError):
            hops_val = 2
        text = (
            f'请为项目「{project}」生成结构化现状简报：\n'
            f'1. 调用 memoweave_kb_query（action="get_node_neighborhood"，query="{project}"，hops={hops_val}，include_timeline=true）；\n'
            f'2. 调用 memoweave_kb_query（action="list_open_commitments"，query="{project}"，status="open"）；\n'
            '3. 按「项目定位与关键人员」「近期真实进展（区分近期活跃 vs 历史阶段）」「关键决策与风险」「未完成待办与下一步」四段输出，并附上证据引用。'
        )
    elif prompt_name == 'meeting_prep':
        subject = _clean_prompt_arg(args.get('subject'), 160)
        if not subject:
            return None, {'code': -32602, 'message': 'Prompt "meeting_prep" requires non-empty argument "subject".'}
        raw_days = args.get('days')
        try:
            days_val = max(1, min(14, int(raw_days))) if raw_days not in (None, '') else 14
        except (TypeError, ValueError):
            days_val = 14
        text = (
            f'请为即将围绕「{subject}」召开的会议准备一页式会前背景简报，依次调用：\n'
            f'1. memoweave_kb_query（action="get_node_neighborhood"，query="{subject}"，hops=2，include_timeline=true）梳理关联项目、关键人物与证据引用；\n'
            f'2. memoweave_kb_query（action="query_kg"，query="{subject}"，hops=2）检查跨模态依据（语音/屏幕/文档）及历史决策变更或冲突；\n'
            f'3. memoweave_kb_query（action="list_open_commitments"，query="{subject}"，status="open"）与 memoweave_kb_query（action="get_daily_digest"，days={days_val}，limit=30）汇总近 {days_val} 日项目进展、未完成承诺与语音重点标记。\n'
            '请严格基于真实返回证据，按「关键背景与相关人」「近两周真实进展与语音重点」「历史决议与待拍板分歧」「未完成承诺与建议会议议程」四段输出。'
        )
    else:  # strategic_review
        ws_id = _clean_prompt_arg(args.get('workstream_id'), 128)
        sev = _clean_prompt_arg(args.get('severity'), 16).lower() or 'all'
        if sev not in ('all', 'high', 'medium', 'low'):
            sev = 'all'
        ws_hint = f'、workstream_id="{ws_id}"' if ws_id else ''
        sev_hint = f'（重点聚焦 severity="{sev}" 级别）' if sev != 'all' else ''
        text = (
            f'请执行全局工作脉络战略复盘{sev_hint}，依次调用：\n'
            '1. memoweave_kb_query（action="list_workstreams"，include_archived=false，limit=24）查看全部活跃工作脉络的健康状态与最新里程碑；\n'
            f'2. memoweave_kb_query（action="list_weave_insights"，status="active"{ws_hint}，limit=30）读取跨文档隐性依赖、口径冲突、反复卡点与行动建议；\n'
            '3. memoweave_kb_query（action="list_open_commitments"，status="open"，limit=30）交叉核对未关闭承诺。\n'
            '请严格引用真实 evidence_refs，按「高危卡点与跨脉络依赖」「待拍板口径冲突与更替」「本周最高杠杆 Top-3 优先行动」三段输出，不得编造事实。'
        )

    return {
        'description': meta['description'],
        'messages': [
            {
                'role': 'user',
                'content': {'type': 'text', 'text': text},
            }
        ],
    }, None


def handle_message(msg, *, local_instance=False, discovery_file=None):
    if not isinstance(msg, dict):
        return None
    req_id = msg.get('id')
    method = str(msg.get('method') or '')
    params = msg.get('params') if isinstance(msg.get('params'), dict) else {}
    if method == 'notifications/initialized' or req_id is None:
        return None
    if method == 'initialize':
        proto = str(params.get('protocolVersion') or _PROTOCOL_VERSION)
        return {
            'jsonrpc': '2.0',
            'id': req_id,
            'result': {
                'protocolVersion': proto,
                'capabilities': {
                    'tools': {},
                    'resources': {'subscribe': False, 'listChanged': False},
                    'prompts': {'listChanged': False},
                },
                'serverInfo': {'name': 'memoweave-kb', 'version': _SERVER_VERSION},
            },
        }
    if method == 'ping':
        return {'jsonrpc': '2.0', 'id': req_id, 'result': {}}
    if method == 'prompts/list':
        return {'jsonrpc': '2.0', 'id': req_id, 'result': {'prompts': list(MCP_PROMPTS)}}
    if method == 'prompts/get':
        res, err = _get_prompt(params.get('name'), params.get('arguments'))
        if err is not None:
            return {'jsonrpc': '2.0', 'id': req_id, 'error': err}
        return {'jsonrpc': '2.0', 'id': req_id, 'result': res}
    if method == 'resources/list':
        return {'jsonrpc': '2.0', 'id': req_id, 'result': {'resources': list(MCP_RESOURCES)}}
    if method == 'resources/read':
        res, err = _read_resource(
            params.get('uri'),
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        if err is not None:
            return {'jsonrpc': '2.0', 'id': req_id, 'error': err}
        return {'jsonrpc': '2.0', 'id': req_id, 'result': res}
    if method == 'tools/list':
        tools, err_code, err_msg = _fetch_tools_list(
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        if err_code is not None:
            return {
                'jsonrpc': '2.0',
                'id': req_id,
                'error': {
                    'code': -32001,
                    'message': err_msg or _LOCAL_MCP_HINT,
                    'data': {'code': err_code},
                },
            }
        return {'jsonrpc': '2.0', 'id': req_id, 'result': {'tools': tools}}
    if method == 'tools/call':
        text, is_err = _call_tool(
            params.get('name'),
            params.get('arguments'),
            local_instance=local_instance,
            discovery_file=discovery_file,
        )
        content = [{'type': 'text', 'text': text}]
        if not is_err:
            temporal_block = _build_temporal_text_block(text)
            if temporal_block:
                content.append({'type': 'text', 'text': temporal_block})
        return {
            'jsonrpc': '2.0',
            'id': req_id,
            'result': {'content': content, 'isError': is_err},
        }
    return {
        'jsonrpc': '2.0',
        'id': req_id,
        'error': {'code': -32601, 'message': f'Method not found: {method}'},
    }


def _sanitize_doctor_obj(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            kl = str(k).lower()
            if 'token' in kl or 'secret' in kl or 'authorization' in kl or 'password' in kl:
                continue
            out[k] = _sanitize_doctor_obj(v)
        return out
    if isinstance(obj, list):
        return [_sanitize_doctor_obj(x) for x in obj]
    return obj


def render_client_config(client, *, discovery_file=None, python_exe=None, script_path=None):
    """Render ready-to-paste external MCP client configuration (always passing -B & PYTHONDONTWRITEBYTECODE=1)."""
    py = str(python_exe or sys.executable)
    script = str(script_path or Path(__file__).resolve())
    disc_path = discovery_file or default_discovery_path()
    disc = str(disc_path) if disc_path is not None else 'local-mcp-bridge.json'
    args = ['-B', script, '--local-instance', '--discovery-file', disc]

    if client == 'json':
        return json.dumps(
            {
                'mcpServers': {
                    'memoweave': {
                        'command': py,
                        'args': args,
                        'env': {'PYTHONDONTWRITEBYTECODE': '1'},
                    }
                }
            },
            ensure_ascii=False,
            indent=2,
        )
    if client == 'codex':
        toml_args = ', '.join(json.dumps(a, ensure_ascii=False) for a in args)
        return (
            '[mcp_servers.memoweave]\n'
            f'command = {json.dumps(py, ensure_ascii=False)}\n'
            f'args = [{toml_args}]\n\n'
            '[mcp_servers.memoweave.env]\n'
            'PYTHONDONTWRITEBYTECODE = "1"'
        )
    if client == 'claude-code':
        return (
            'claude mcp add -e PYTHONDONTWRITEBYTECODE=1 memoweave -- '
            f'"{py}" -B "{script}" --local-instance --discovery-file "{disc}"'
        )
    if client == 'hermes':
        yaml_args = '\n'.join(f'      - {json.dumps(a, ensure_ascii=False)}' for a in args)
        return (
            'mcp_servers:\n'
            '  memoweave:\n'
            f'    command: {json.dumps(py, ensure_ascii=False)}\n'
            '    args:\n'
            f'{yaml_args}\n'
            '    env:\n'
            '      PYTHONDONTWRITEBYTECODE: "1"'
        )
    raise ValueError(f'Unsupported client format: {client}')


def run_doctor(*, local_instance=True, discovery_file=None):
    """Verify local MCP bridge reachability and capabilities without ever printing raw Bearer tokens."""
    disc_path = Path(discovery_file) if discovery_file else default_discovery_path()
    url, token, mode, err_code, err_msg = resolve_bridge_target(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    report = {
        'ok': False,
        'server_version': _SERVER_VERSION,
        'mode': mode,
        'discovery_file': str(disc_path) if disc_path is not None else None,
        'resource_count': len(MCP_RESOURCES),
        'prompt_count': len(MCP_PROMPTS),
        'prompts': [p['name'] for p in MCP_PROMPTS],
    }
    if not url or not token:
        report['error_code'] = err_code or 'local_mcp_not_running'
        report['message'] = err_msg or _LOCAL_MCP_HINT
        report['remediation'] = [
            '1. 启动织记（MemoWeave）桌面客户端。',
            '2. 在「设置 → 进阶与开发者选项 → 开发者与外接集成」中开启「本地 MCP 控制服务」开关。',
            '3. 再次运行 --doctor 验证本机回环连通性。',
        ]
        return report, 1

    report['url'] = url
    health_raw, health_err = _fetch_bridge_health(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    try:
        health_parsed = _sanitize_doctor_obj(json.loads(health_raw))
    except ValueError:
        health_parsed = {'raw': str(health_raw)[:240]}
    report['health'] = health_parsed

    tools, list_err_code, list_err_msg = _fetch_tools_list(
        local_instance=local_instance,
        discovery_file=discovery_file,
    )
    if health_err or list_err_code is not None:
        report['error_code'] = list_err_code or 'bridge_unhealthy'
        report['message'] = list_err_msg or _LOCAL_MCP_HINT
        report['remediation'] = [
            '1. 确认织记客户端正在运行且未触发「全局紧急停止」。',
            '2. 在「设置 → 进阶与开发者选项 → 开发者与外接集成」中关闭后重新开启「本地 MCP 控制服务」，刷新发现文件与端口。',
        ]
        return report, 1

    report['ok'] = True
    report['tool_count'] = len(tools or [])
    report['tools'] = [t['name'] for t in (tools or []) if isinstance(t, dict) and t.get('name')]
    return report, 0


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description='MemoWeave stdio MCP server')
    parser.add_argument(
        '--local-instance',
        '--local',
        dest='local_instance',
        action='store_true',
        help='Connect to a running MemoWeave desktop instance via local-mcp-bridge.json',
    )
    parser.add_argument(
        '--discovery-file',
        dest='discovery_file',
        default=None,
        help='Explicit path to local-mcp-bridge.json (implies local-instance discovery mode)',
    )
    parser.add_argument(
        '--doctor',
        dest='doctor',
        action='store_true',
        help='Probe local MemoWeave MCP bridge connectivity and print a sanitized JSON diagnostic report',
    )
    parser.add_argument(
        '--print-config',
        dest='print_config',
        choices=['json', 'codex', 'claude-code', 'hermes'],
        default=None,
        help='Print a ready-to-paste external MCP client configuration snippet (with -B & PYTHONDONTWRITEBYTECODE=1)',
    )
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    if args.print_config:
        sys.stdout.write(
            render_client_config(
                args.print_config,
                discovery_file=args.discovery_file,
            )
            + '\n'
        )
        sys.stdout.flush()
        return 0
    if args.doctor:
        use_local = args.local_instance or bool(args.discovery_file) or not os.environ.get('MEMOWEAVE_RETRIEVAL_URL')
        report, code = run_doctor(
            local_instance=use_local,
            discovery_file=args.discovery_file,
        )
        sys.stdout.write(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
        sys.stdout.flush()
        return code

    stdin = sys.stdin.buffer
    stdout = sys.stdout.buffer
    while True:
        raw = stdin.readline(262145)
        if not raw:
            break
        if len(raw) > 262144:
            continue
        line = raw.decode('utf8', errors='replace').strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        reply = handle_message(
            msg,
            local_instance=args.local_instance,
            discovery_file=args.discovery_file,
        )
        if reply is not None:
            stdout.write((json.dumps(reply, ensure_ascii=False) + '\n').encode('utf8'))
            stdout.flush()
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
