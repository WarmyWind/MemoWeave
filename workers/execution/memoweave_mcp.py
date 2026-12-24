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
import sys
import urllib.error
import urllib.parse
import urllib.request

_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
_PROTOCOL_VERSION = '2024-11-05'
_MAX_LEGACY_BODY_BYTES = 16384
_MAX_UNIFIED_BODY_BYTES = 65536
_MAX_RESPONSE_BYTES = 524288
_LIST_TIMEOUT_SECS = 8.0
_CALL_TIMEOUT_SECS = 20.0

_LOCAL_MCP_HINT = (
    '织记「本地 MCP 控制服务」未启用或未运行。'
    '请在织记客户端「设置」中开启「本地 MCP 控制服务」后重试。'
)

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
            {'ok': False, 'error': {'code': 'payload_too_large', 'message': '工具调用参数超过 64 KiB 限制。'}},
            ensure_ascii=False,
        ), True
    req = urllib.request.Request(
        url + '/v1/tools/call',
        data=body,
        headers=_auth_headers(token, include_json_content_type=True),
        method='POST',
    )
    try:
        with _OPENER.open(req, timeout=_CALL_TIMEOUT_SECS) as resp:
            text = resp.read(_MAX_RESPONSE_BYTES).decode('utf8', errors='replace')
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            _set_unified_cap(url, token, False)
            endpoint = _TOOL_ENDPOINTS.get(tool_name)
            if endpoint:
                return _call_legacy_endpoint(url, token, endpoint, args_obj)
            return json.dumps({'error': 'unknown_tool'}, ensure_ascii=False), True
        raw = exc.read(8192).decode('utf8', errors='replace').strip()
        if raw:
            return raw, True
        return json.dumps({'ok': False, 'error': {'code': f'http_{exc.code}', 'message': f'织记桥接返回 HTTP {exc.code}。'}}, ensure_ascii=False), True
    except (OSError, ValueError):
        if mode == 'local':
            return json.dumps(
                {'ok': False, 'error': {'code': 'local_mcp_not_running', 'message': _LOCAL_MCP_HINT}},
                ensure_ascii=False,
            ), True
        return json.dumps(
            {'ok': False, 'error': {'code': 'bridge_unreachable', 'message': '无法连接到织记本地桥接服务。'}},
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
    if not lines:
        return None
    return '\n'.join(lines)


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
                'capabilities': {'tools': {}},
                'serverInfo': {'name': 'memoweave-kb', 'version': '2.0.0'},
            },
        }
    if method == 'ping':
        return {'jsonrpc': '2.0', 'id': req_id, 'result': {}}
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
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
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


if __name__ == '__main__':
    main()
