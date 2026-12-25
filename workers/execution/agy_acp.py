"""Allowlisted Antigravity CLI (agy) ACP stdio driver; no domain DB or implicit tools.

Communicates over `agy acp --stdio --disable-telemetry` JSON-RPC 2.0. Never reads
credential files directly or persists RPC/stderr payloads.
"""
from collections import deque
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import sys
import threading
import time

from codex_appserver import (
    MEMOWEAVE_TOOL_LABELS_CN,
    ProtocolFailure,
    summarize_memoweave_tool_call,
    summarize_memoweave_tool_output,
)
from process_job import JobProcess, child_environment

BACKEND_ID = 'installed-agy-acp-v1'
PROVIDER_ID = 'antigravity'


def is_supported_agy_version(version):
    if not isinstance(version, str):
        return False
    m = re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)', version)
    if not m:
        return False
    return int(m[1]) >= 1


def default_agy_executable():
    candidate = shutil.which('agy')
    if candidate:
        p = Path(candidate)
        if p.is_file() and p.suffix.lower() == '.exe':
            return str(p.resolve())
    for root_env, parts in [
        ('LOCALAPPDATA', ('agy', 'bin', 'agy.exe')),
        ('USERPROFILE', ('AppData', 'Local', 'agy', 'bin', 'agy.exe')),
    ]:
        base = os.environ.get(root_env)
        if base:
            installed = Path(base).joinpath(*parts)
            if installed.is_absolute() and installed.is_file():
                return str(installed.resolve())
    return None


def executable_binding(executable):
    path = Path(executable).resolve(strict=True)
    if (
        not path.is_absolute()
        or str(path).startswith('\\\\')
        or path.suffix.lower() != '.exe'
        or path.stat().st_size > 512 << 20
    ):
        raise ProtocolFailure('invalid_executable')
    with path.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    return {'executable': str(path), 'executable_sha256': digest}


def bound_agy_executable(binding=None):
    if binding is None:
        candidate = default_agy_executable()
        if not candidate:
            raise ProtocolFailure('missing_executable')
        return executable_binding(candidate)
    if (
        not isinstance(binding, dict)
        or set(binding) != {'executable', 'executable_sha256'}
        or not all(isinstance(v, str) for v in binding.values())
    ):
        raise ProtocolFailure('invalid_executable_binding')
    actual = executable_binding(binding['executable'])
    if actual != binding:
        raise ProtocolFailure('executable_changed')
    return actual


def agy_version(executable):
    if not executable or not Path(executable).is_file():
        raise ProtocolFailure('missing_executable')
    env = {
        k: v
        for k, v in os.environ.items()
        if k.upper() in (
            'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'PATH', 'PATHEXT',
            'USERPROFILE', 'LOCALAPPDATA', 'APPDATA',
        )
    }
    proc = JobProcess([str(executable), '--version'], str(Path(executable).parent), env, max_processes=4, max_memory_mb=1024)
    proc.stdin.close()
    try:
        chunks = []
        reader = threading.Thread(target=lambda: chunks.append(proc.stdout.read(8193)), daemon=True)
        reader.start()
        deadline = time.monotonic() + 5
        while proc.poll() is None and time.monotonic() < deadline and not (chunks and len(chunks[0]) > 8192):
            time.sleep(0.01)
        if proc.poll() is None:
            proc.kill()
        code = proc.wait(timeout=2)
        proc.terminate()
        reader.join(timeout=1)
        if code or not chunks or len(chunks[0]) > 8192:
            raise ProtocolFailure('incompatible_version')
        text = chunks[0].decode('utf8', errors='replace').strip()
        m = re.fullmatch(r'(?:agy\s+)?v?([0-9]+\.[0-9]+\.[0-9]+)', text)
        if not m or not is_supported_agy_version(m[1]):
            raise ProtocolFailure('incompatible_version')
        return m[1]
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2)
        proc.close()


_HOST_ACP_KINDS = frozenset({
    'execute', 'shell', 'command', 'terminal', 'edit', 'write', 'delete',
    'read', 'file', 'patch', 'fs',
    'fetch', 'network', 'browser', 'search', 'web',
})

_MEMOWEAVE_ALLOWED_TOOL_NAMES = frozenset({
    'memoweave_kb_search',
    'memoweave_kb_query',
    'memoweave_ui_preferences',
    'memoweave_export_knowledge',
    'memoweave_kb_manage',
    'memoweave_tasks_and_notices',
    'memoweave_capture_and_perception',
    'memoweave_app_settings',
    'memoweave_agent_and_models',
    'memoweave_phone_sync',
    'memoweave_workspace_navigate',
    'memoweave_search_memory',
    'memoweave_query_kg',
    'memoweave_filter_timeline',
    'memoweave_get_source_slice',
    'memoweave_list_visual_sources',
    'search_memory',
    'query_kg',
    'filter_timeline',
    'get_source_slice',
    'list_visual_sources',
})

_MEMOWEAVE_SERVER_PREFIXES = (
    'memoweave_kb/',
    'memoweave_kb:',
    'mcp__memoweave_kb__',
)


def _is_memoweave_acp_name(value):
    s = str(value or '').strip().lower()
    if not s:
        return False
    for prefix in _MEMOWEAVE_SERVER_PREFIXES:
        if s.startswith(prefix):
            s = s[len(prefix):]
            break
    return s in _MEMOWEAVE_ALLOWED_TOOL_NAMES


def _is_memoweave_acp_tool_update(update, allowed_ids=None):
    if not isinstance(update, dict):
        return False
    tool_id = str(update.get('toolCallId') or update.get('id') or '').strip()
    kind = str(update.get('kind') or '').strip().lower()
    if kind in _HOST_ACP_KINDS:
        return False
    server = str(
        update.get('server') or update.get('mcpServer') or update.get('serverName') or ''
    ).strip().lower()
    if server and server != 'memoweave_kb':
        return False
    name = str(
        update.get('name') or update.get('toolName') or update.get('tool') or ''
    ).strip()
    if name:
        matched = _is_memoweave_acp_name(name)
    elif tool_id and allowed_ids is not None and tool_id in allowed_ids:
        matched = True
    else:
        matched = False
    if matched and tool_id and allowed_ids is not None:
        allowed_ids.add(tool_id)
    return matched


def _is_memoweave_acp_permission(params, allowed_ids=None):
    if not isinstance(params, dict):
        return False
    tc = params.get('toolCall')
    if not isinstance(tc, dict):
        return False
    return _is_memoweave_acp_tool_update(tc, allowed_ids=allowed_ids)


_MEMOWEAVE_TOOL_CN = MEMOWEAVE_TOOL_LABELS_CN


def _extract_mcp_input_brief(raw_input):
    if isinstance(raw_input, str):
        try:
            raw_input = json.loads(raw_input)
        except Exception:
            txt = raw_input.strip()
            return txt[:96] if txt else ''
    if not isinstance(raw_input, dict):
        return ''
    parts = []
    for k in ('query', 'q', 'keyword', 'keywords', 'entity', 'name', 'topic', 'text', 'source_id', 'node_id', 'command', 'path'):
        val = raw_input.get(k)
        if isinstance(val, str) and val.strip():
            parts.append(val.strip()[:72])
            break
    d_from = str(raw_input.get('date_from') or raw_input.get('from') or '').strip()
    d_to = str(raw_input.get('date_to') or raw_input.get('to') or '').strip()
    if d_from or d_to:
        parts.append(f'{d_from or "…"}~{d_to or "…"}')
    kinds = raw_input.get('kinds') or raw_input.get('kind')
    if isinstance(kinds, list) and kinds:
        parts.append('/'.join(str(x) for x in kinds[:3]))
    elif isinstance(kinds, str) and kinds.strip():
        parts.append(kinds.strip())
    return ' · '.join(p for p in parts if p)[:110]


def _extract_mcp_output_brief(raw_output):
    if raw_output is None:
        return ''
    obj = raw_output
    if isinstance(obj, list):
        texts = []
        for item in obj:
            if isinstance(item, dict) and isinstance(item.get('text'), str):
                texts.append(item['text'])
            elif isinstance(item, dict) and isinstance(item.get('content'), dict) and isinstance(item['content'].get('text'), str):
                texts.append(item['content']['text'])
        obj = '\n'.join(texts) if texts else obj
    if isinstance(obj, dict) and isinstance(obj.get('content'), list):
        return _extract_mcp_output_brief(obj['content'])
    if isinstance(obj, str):
        trimmed = obj.strip()
        if not trimmed:
            return ''
        if trimmed.startswith('{') or trimmed.startswith('['):
            try:
                obj = json.loads(trimmed)
            except Exception:
                return trimmed.splitlines()[0][:80]
        else:
            first = next((ln.strip() for ln in trimmed.splitlines() if ln.strip()), '')
            return first[:80]
    if isinstance(obj, dict):
        for list_key, unit in (('hits', '条记忆'), ('results', '条结果'), ('nodes', '个图谱节点'), ('entries', '条时间线'), ('items', '项'), ('sources', '份来源')):
            arr = obj.get(list_key)
            if isinstance(arr, list):
                sample = ''
                if arr and isinstance(arr[0], dict):
                    sample = str(arr[0].get('label') or arr[0].get('title') or arr[0].get('name') or '').strip()
                    if '\\' in sample or '/' in sample:
                        sample = sample.replace('\\', '/').rsplit('/', 1)[-1]
                return f'命中 {len(arr)} {unit}' + (f'（含 {sample[:32]}）' if sample else '')
        if isinstance(obj.get('text'), str) and obj['text'].strip():
            return obj['text'].strip().splitlines()[0][:72]
    if isinstance(obj, list):
        return f'返回 {len(obj)} 条记录'
    return ''


def _clean_mcp_tool_label(raw_name):
    s = str(raw_name or '').strip()
    low = s.lower()
    for prefix in ('mcp tool ', 'mcp_tool ', 'mcp:', 'mcp__memoweave_kb__', 'memoweave_kb:', 'memoweave_kb/', 'memoweave_kb.'):
        if low.startswith(prefix):
            s = s[len(prefix):].strip()
            low = s.lower()
    for key, cn in _MEMOWEAVE_TOOL_CN.items():
        if key in low:
            return cn
    return s


def _summarize_acp_tool_call(update, prev_summary=''):
    tool_id = str(update.get('toolCallId') or update.get('id') or '')
    kind = str(update.get('kind') or update.get('name') or 'tool')
    raw_status = str(update.get('status') or 'in_progress').lower()
    if raw_status in ('completed', 'done', 'succeeded', 'success'):
        status = 'completed'
    elif raw_status in ('failed', 'error', 'cancelled', 'canceled', 'denied', 'rejected'):
        status = 'failed'
    else:
        status = 'running'
    title = str(update.get('title') or '').strip()
    name = str(update.get('name') or '').strip()
    locations = update.get('locations')
    loc_paths = []
    if isinstance(locations, list):
        for loc in locations[:3]:
            if isinstance(loc, dict) and loc.get('path'):
                loc_paths.append(str(loc['path']))
    raw_in = update.get('rawInput') or update.get('input') or update.get('arguments')
    raw_out = update.get('rawOutput') or update.get('output') or update.get('content')
    mw_summary = summarize_memoweave_tool_call(name or title or kind, raw_in, raw_out)
    if mw_summary:
        base_prev = str(prev_summary or '').split(' → ', 1)[0].strip()
        if ' · ' not in mw_summary and ' → ' in mw_summary and base_prev and ' · ' in base_prev:
            out_part = mw_summary.split(' → ', 1)[1]
            mw_summary = f'{base_prev} → {out_part}'
        elif ' · ' not in mw_summary and ' → ' not in mw_summary and base_prev and ' · ' in base_prev:
            mw_summary = base_prev
        return {'id': tool_id, 'kind': kind, 'summary': mw_summary[:280], 'status': status}
    in_brief = _extract_mcp_input_brief(raw_in)
    out_brief = summarize_memoweave_tool_output(raw_out) or _extract_mcp_output_brief(raw_out)
    label = _clean_mcp_tool_label(name or title or kind)
    base_prev = str(prev_summary or '').split(' → ', 1)[0].strip()

    if label and in_brief:
        head = f'{label} · {in_brief}'
    elif base_prev and (' · ' in base_prev or '：' in base_prev) and not in_brief:
        head = base_prev
    elif label and loc_paths:
        head = f'{label} · {", ".join(loc_paths)}'
    elif label:
        head = label
    else:
        head = f'工具步骤: {kind}'

    summary = f'{head} → {out_brief}' if out_brief else head
    return {'id': tool_id, 'kind': kind, 'summary': summary[:280], 'status': status}


def _format_permission_prompt(params):
    tc = params.get('toolCall') if isinstance(params.get('toolCall'), dict) else {}
    title = str(tc.get('title') or '').strip()
    kind = str(tc.get('kind') or tc.get('name') or '').strip()
    raw_input = tc.get('rawInput')
    summary = title or (f'请求执行: {kind}' if kind else '请求执行本地操作')
    lines = []
    if kind:
        lines.append(f'类型: {kind}')
    locations = tc.get('locations')
    if isinstance(locations, list):
        paths = [str(l.get('path')) for l in locations[:5] if isinstance(l, dict) and l.get('path')]
        if paths:
            lines.append('路径: ' + ', '.join(paths))
    if isinstance(raw_input, dict):
        for k in ('command', 'cmd', 'path', 'targetFile', 'AbsolutePath', 'CommandLine'):
            val = raw_input.get(k)
            if val:
                lines.append(f'{k}: {val}')
    elif isinstance(raw_input, str) and raw_input.strip():
        lines.append(raw_input.strip()[:800])
    details = '\n'.join(lines)
    return summary[:240], details[:2000]


def _extract_json_object(text):
    stripped = text.strip()
    if not stripped:
        raise ProtocolFailure('invalid_final_json')
    try:
        parsed = json.loads(stripped)
        if isinstance(parsed, dict):
            return parsed
    except ValueError:
        pass
    fenced = re.search(r'```(?:json)?\s*(\{.*\})\s*```', stripped, re.S)
    if fenced:
        try:
            parsed = json.loads(fenced[1])
            if isinstance(parsed, dict):
                return parsed
        except ValueError:
            pass
    start = stripped.find('{')
    while start != -1:
        depth = 0
        in_str = False
        esc = False
        for i in range(start, len(stripped)):
            ch = stripped[i]
            if in_str:
                if esc:
                    esc = False
                elif ch == '\\':
                    esc = True
                elif ch == '"':
                    in_str = False
            else:
                if ch == '"':
                    in_str = True
                elif ch == '{':
                    depth += 1
                elif ch == '}':
                    depth -= 1
                    if depth == 0:
                        try:
                            parsed = json.loads(stripped[start:i + 1])
                            if isinstance(parsed, dict):
                                return parsed
                        except ValueError:
                            pass
                        break
        start = stripped.find('{', start + 1)
    raise ProtocolFailure('invalid_final_json')


def _is_auth_error_text(text):
    lower = str(text or '').lower()
    return any(
        tok in lower
        for tok in (
            'unauthenticated', 'not authenticated', 'not logged in', 'login required',
            'missing auth', 'missing credentials', 'invalid_grant', 'token expired',
            'auth required', 'sign in', 'agy login',
        )
    )


_UUID_RE = re.compile(r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$', re.I)


def _agy_cli_data_dir():
    home = os.environ.get('USERPROFILE') or os.environ.get('HOME')
    if not home:
        return None
    root = Path(home) / '.gemini' / 'antigravity-cli'
    return root if root.is_dir() and not root.is_symlink() else None


def _cleanup_agy_sessions(session_ids, pid=None, started_wall=None):
    root = _agy_cli_data_dir()
    if root is None:
        return
    for raw_sid in session_ids:
        sid = str(raw_sid or '').strip()
        if not _UUID_RE.fullmatch(sid):
            continue
        for rel in (
            ('conversations', f'{sid}.pb'),
            ('conversations', f'{sid}.db'),
            ('conversations', f'{sid}.db-wal'),
            ('conversations', f'{sid}.db-shm'),
            ('annotations', f'{sid}.pbtxt'),
            ('presence', f'{sid}.lock'),
        ):
            target = root.joinpath(*rel)
            try:
                if target.is_file() and not target.is_symlink():
                    target.unlink()
            except OSError:
                pass
        brain = root / 'brain' / sid
        try:
            if brain.is_dir() and not brain.is_symlink():
                shutil.rmtree(brain, ignore_errors=True)
        except OSError:
            pass
    if pid and started_wall is not None:
        log_dir = root / 'log'
        try:
            if log_dir.is_dir() and not log_dir.is_symlink():
                suffix = f'-{int(pid)}.log'
                for entry in log_dir.iterdir():
                    if (
                        entry.name.startswith('acp-server-')
                        and entry.name.endswith(suffix)
                        and entry.is_file()
                        and not entry.is_symlink()
                    ):
                        if entry.stat().st_mtime >= started_wall - 2.0:
                            entry.unlink(missing_ok=True)
        except OSError:
            pass


class AgyAcpServer:
    def __init__(
        self,
        executable,
        cwd,
        *,
        live=lambda: True,
        allow_tools=False,
        execution_mode='read_only',
        on_activity=None,
        on_approval=None,
        on_delta=None,
        on_thinking=None,
        cleanup_ephemeral=True,
        retrieval_bridge=None,
    ):
        self.live = live
        self.allow_tools = bool(allow_tools) and execution_mode != 'read_only'
        self.execution_mode = execution_mode
        self.retrieval_bridge = retrieval_bridge if isinstance(retrieval_bridge, dict) else None
        self._allowed_mcp_tool_ids = set()
        self.on_activity = on_activity
        self.on_approval = on_approval
        self.on_delta = on_delta
        self.on_thinking = on_thinking
        self.turn_sent = False
        self.closed = False
        self.harness_version = None
        self.protocol_sha256 = None
        self.configuration_sha256 = None
        self.session_id = None
        self.cleanup_ephemeral = bool(cleanup_ephemeral)
        self._created_sessions = set()
        self._started_wall = time.time()
        self.native_items = 0
        self.usage = None
        self.tool_steps = []
        self.rejected_approvals = []
        self._sequence = 0
        self._prompt_id = None
        self._approval_wait_seconds = 0.0
        self._stderr_tail = deque(maxlen=8)

        args = [str(executable), 'acp', '--stdio', '--disable-telemetry']
        if not self.allow_tools:
            args.extend(['--include-default-customizations=false', '--sandbox'])
        elif self.execution_mode == 'full_access':
            args.append('--dangerously-skip-permissions')

        env = child_environment()
        env.pop('MEMOWEAVE_RETRIEVAL_URL', None)
        env.pop('MEMOWEAVE_RETRIEVAL_TOKEN', None)
        self.process = JobProcess(
            args,
            cwd,
            env,
            max_processes=16 if self.allow_tools else 8,
            max_memory_mb=4096 if self.allow_tools else 2048,
        )
        self.messages = queue.Queue(maxsize=4096)
        self.pending = deque()

        out_stream = self.process.stdout

        def reader():
            try:
                while True:
                    line = out_stream.readline((4 << 20) + 1)
                    if not line:
                        break
                    if len(line) > 4 << 20:
                        raise ValueError()
                    raw = line.decode('utf8', errors='replace').strip()
                    if not raw:
                        continue
                    try:
                        msg = json.loads(raw)
                    except ValueError:
                        continue
                    if isinstance(msg, dict):
                        self.messages.put(msg)
            except (ValueError, OSError):
                self.messages.put({'_protocol_failure': True})
            finally:
                self.messages.put({'_closed': True})

        threading.Thread(target=reader, daemon=True).start()

        err_stream = self.process.stderr

        def drain():
            try:
                for line in iter(lambda: err_stream.readline(4096), b''):
                    txt = line.decode('utf8', errors='replace').strip()
                    if txt:
                        self._stderr_tail.append(txt[:240])
            except (OSError, ValueError):
                pass

        threading.Thread(target=drain, daemon=True).start()

    def send(self, payload):
        try:
            self.process.stdin.write(json.dumps(payload, ensure_ascii=False).encode('utf8') + b'\n')
            self.process.stdin.flush()
        except (OSError, ValueError):
            raise ProtocolFailure('connection_closed') from None

    def _next_raw(self, deadline):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ProtocolFailure('timeout')
        try:
            msg = self.messages.get(timeout=min(0.15, remaining))
        except queue.Empty:
            return None
        if msg.get('_closed'):
            tail = ' '.join(self._stderr_tail)
            if _is_auth_error_text(tail):
                raise ProtocolFailure('missing_authentication')
            raise ProtocolFailure('connection_closed')
        if msg.get('_protocol_failure'):
            raise ProtocolFailure('invalid_protocol')
        return msg

    def request(self, method, params, timeout=30):
        self._sequence += 1
        req_id = self._sequence
        self.send({'jsonrpc': '2.0', 'id': req_id, 'method': method, 'params': params})
        deadline = time.monotonic() + timeout
        deferred = []
        while True:
            if not self.live():
                raise ProtocolFailure('cancelled_before_model_send')
            msg = self._next_raw(deadline)
            if msg is None:
                continue
            if 'method' not in msg and msg.get('id') == req_id:
                for item in deferred:
                    self.pending.append(item)
                if 'error' in msg:
                    err = msg['error'] or {}
                    err_msg = str(err.get('message') or '')
                    if _is_auth_error_text(err_msg):
                        raise ProtocolFailure('missing_authentication')
                    raise ProtocolFailure('rpc_rejected_' + method.replace('/', '_'))
                result = msg.get('result')
                if not isinstance(result, dict):
                    raise ProtocolFailure('incompatible_schema')
                return result
            deferred.append(msg)

    def initialize(self, harness_version):
        self.harness_version = harness_version
        res = self.request(
            'initialize',
            {
                'protocolVersion': 1,
                'clientCapabilities': {},
                'clientInfo': {'name': 'memoweave', 'version': '0.1.0'},
            },
            timeout=15,
        )
        proto_ver = res.get('protocolVersion')
        if proto_ver != 1:
            raise ProtocolFailure('incompatible_protocol')
        caps = res.get('agentCapabilities') if isinstance(res.get('agentCapabilities'), dict) else {}
        agent_info = res.get('agentInfo') if isinstance(res.get('agentInfo'), dict) else {}
        canonical = {
            'backend_id': BACKEND_ID,
            'harness_version': self.harness_version,
            'protocol_version': proto_ver,
            'agent_name': str(agent_info.get('name') or ''),
            'capability_keys': sorted(str(k) for k in caps.keys()),
        }
        self.protocol_sha256 = hashlib.sha256(
            json.dumps(canonical, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf8')
        ).hexdigest()
        return res

    def start_thread(self, cwd, *, mode='read_only'):
        resolved_cwd = str(Path(cwd).resolve())
        res = None
        session_id = None
        current_model = ''
        avail_models = []
        # Antigravity CLI occasionally responds to the first cold session/new before
        # its async model catalog finishes loading (`models: null`). Retry briefly
        # when a sessionId was created without models before reporting unauthenticated.
        for delay in (0.0, 0.4, 0.8):
            if delay > 0:
                end = time.monotonic() + delay
                while time.monotonic() < end:
                    if not self.live():
                        raise ProtocolFailure('cancelled_before_model_send')
                    time.sleep(0.05)
            mcp_servers = []
            if self.retrieval_bridge:
                mcp_script = Path(__file__).resolve().parent / 'memoweave_mcp.py'
                if mcp_script.is_file():
                    mcp_servers.append({
                        'name': 'memoweave_kb',
                        'command': sys.executable,
                        'args': ['-B', '-X', 'utf8', '-u', str(mcp_script)],
                        'env': [
                            {'name': 'PYTHONDONTWRITEBYTECODE', 'value': '1'},
                            {'name': 'MEMOWEAVE_RETRIEVAL_URL', 'value': str(self.retrieval_bridge['url'])},
                            {'name': 'MEMOWEAVE_RETRIEVAL_TOKEN', 'value': str(self.retrieval_bridge['token'])},
                        ],
                    })
            res = self.request('session/new', {'cwd': resolved_cwd, 'mcpServers': mcp_servers}, timeout=30)
            session_id = res.get('sessionId')
            if session_id:
                self._created_sessions.add(str(session_id))
            models = res.get('models') if isinstance(res.get('models'), dict) else {}
            current_model = str(models.get('currentModelId') or '').strip()
            avail_models = models.get('availableModels') or []
            if session_id and current_model and avail_models:
                break
            if not session_id:
                break
            try:
                self.request('session/close', {'sessionId': str(session_id)}, timeout=1.5)
            except (ProtocolFailure, OSError, ValueError):
                pass
        if not session_id or not current_model or not avail_models:
            raise ProtocolFailure('missing_authentication')
        self.session_id = str(session_id)

        modes_info = res.get('modes') if isinstance(res.get('modes'), dict) else {}
        avail_modes = modes_info.get('availableModes') or []
        mode_ids = []
        for entry in avail_modes:
            if isinstance(entry, dict) and entry.get('id'):
                mode_ids.append(str(entry['id']))
            elif isinstance(entry, str) and entry:
                mode_ids.append(entry)

        target_mode = {'read_only': 'plan', 'request_approval': 'default', 'full_access': 'auto'}.get(mode)
        if not target_mode:
            raise ProtocolFailure('invalid_execution_mode')
        if target_mode in mode_ids:
            self.request('session/set_mode', {'sessionId': self.session_id, 'modeId': target_mode}, timeout=10)

        routing_env = {
            k: v
            for k, v in child_environment().items()
            if k.upper() in ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY', 'GOOGLE_CLOUD_PROJECT']
        }
        # Pin only stable routing/provider/model configuration; `availableModes`
        # fluctuates transiently on cold `agy acp` startup (e.g., omitting `auto`)
        # and is not part of the read-only safety boundary.
        self.configuration_sha256 = hashlib.sha256(
            json.dumps(
                {
                    'provider': PROVIDER_ID,
                    'model': current_model,
                    'routing_environment': routing_env,
                },
                ensure_ascii=False,
                sort_keys=True,
                separators=(',', ':'),
            ).encode('utf8')
        ).hexdigest()

        return {
            'backend_id': BACKEND_ID,
            'harness_version': self.harness_version,
            'protocol_sha256': self.protocol_sha256,
            'model_provider': PROVIDER_ID,
            'model': current_model,
            'data_route': {'kind': 'external', 'provider_id': PROVIDER_ID},
            'capabilities': {
                'structured_drafts': True,
                'ephemeral_threads': True,
                'interruption': True,
                'native_tools': self.allow_tools,
                'original_file_edits': self.allow_tools,
                'external_delivery': False,
                'provider_hard_output_token_limit': False,
            },
        }

    def start_turn(self, text, schema=None):
        if not self.session_id:
            raise ProtocolFailure('missing_session_id')
        self._sequence += 1
        self._prompt_id = self._sequence
        self.turn_sent = True
        self.send(
            {
                'jsonrpc': '2.0',
                'id': self._prompt_id,
                'method': 'session/prompt',
                'params': {
                    'sessionId': self.session_id,
                    'prompt': [{'type': 'text', 'text': text}],
                },
            }
        )

    def _handle_permission_request(self, message):
        req_id = message['id']
        params = message.get('params') or {}
        options = params.get('options') if isinstance(params.get('options'), list) else []
        allow_opt = next(
            (str(o.get('optionId')) for o in options if isinstance(o, dict) and str(o.get('kind') or '').startswith('allow')),
            None,
        )
        if allow_opt is None and options and isinstance(options[0], dict) and options[0].get('optionId'):
            allow_opt = str(options[0]['optionId'])
        reject_opt = next(
            (str(o.get('optionId')) for o in options if isinstance(o, dict) and str(o.get('kind') or '').startswith('reject')),
            None,
        )
        if not self.allow_tools:
            allowed_ids = getattr(self, '_allowed_mcp_tool_ids', None)
            if getattr(self, 'retrieval_bridge', None) and _is_memoweave_acp_permission(params, allowed_ids=allowed_ids) and allow_opt:
                self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': allow_opt}}})
                return
            self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})
            raise ProtocolFailure('unexpected_server_request')
        if self.execution_mode == 'full_access':
            approved = True
        else:
            summary, details = _format_permission_prompt(params)
            approved = False
            if self.on_approval:
                wait_started = time.monotonic()
                approved = bool(self.on_approval(str(req_id), 'session/request_permission', summary, details))
                self._approval_wait_seconds += max(0.0, time.monotonic() - wait_started)
        if not self.live():
            self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})
            return
        if approved and allow_opt:
            self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': allow_opt}}})
        else:
            self.rejected_approvals.append(str(req_id))
            tool_call = params.get('toolCall') if isinstance(params.get('toolCall'), dict) else {}
            call_id = str(tool_call.get('toolCallId') or req_id)
            rejected_summary = summary if self.execution_mode != 'full_access' else '操作请求'
            existing = next((s for s in self.tool_steps if s['id'] == call_id), None)
            if existing:
                existing['status'] = 'rejected'
                step_payload = dict(existing)
            else:
                step_payload = {'id': call_id, 'kind': 'command', 'summary': rejected_summary, 'status': 'rejected'}
                self.tool_steps.append(step_payload)
            if self.on_activity:
                self.on_activity(dict(step_payload))
            if reject_opt:
                self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': reject_opt}}})
            else:
                self.send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})

    def _cancel_active_turn(self):
        if self.session_id:
            try:
                self.send({'jsonrpc': '2.0', 'method': 'session/cancel', 'params': {'sessionId': self.session_id}})
            except ProtocolFailure:
                return 'interrupted'
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            try:
                msg = self.pending.popleft() if self.pending else self._next_raw(deadline)
            except ProtocolFailure:
                break
            if msg is None:
                continue
            if 'id' in msg and 'method' in msg:
                try:
                    self.send({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'outcome': {'outcome': 'cancelled'}}})
                except ProtocolFailure:
                    break
            elif 'method' not in msg and msg.get('id') == self._prompt_id:
                return 'interrupted'
        return 'interrupted'

    def wait_turn(self, timeout=180, expect_json=True):
        deadline = time.monotonic() + timeout
        chunks = []
        while True:
            if not self.live():
                status = self._cancel_active_turn()
                raise ProtocolFailure('cancelled_ack_' + status)
            msg = self.pending.popleft() if self.pending else self._next_raw(deadline)
            if msg is None:
                continue
            if self._approval_wait_seconds > 0:
                deadline += self._approval_wait_seconds
                self._approval_wait_seconds = 0.0
            method = msg.get('method')
            if method:
                if 'id' in msg:
                    if method == 'session/request_permission':
                        self._handle_permission_request(msg)
                    else:
                        self.send({'jsonrpc': '2.0', 'id': msg['id'], 'error': {'code': -32601, 'message': 'Unsupported request'}})
                    continue
                if method == 'session/update':
                    params = msg.get('params') or {}
                    update = params.get('update') if isinstance(params.get('update'), dict) else {}
                    kind = update.get('sessionUpdate')
                    if kind == 'agent_message_chunk':
                        content = update.get('content')
                        if isinstance(content, dict) and content.get('type') == 'text' and isinstance(content.get('text'), str):
                            delta_text = content['text']
                            chunks.append(delta_text)
                            if not expect_json and self.on_delta and delta_text:
                                self.on_delta(delta_text)
                    elif kind == 'agent_thought_chunk':
                        content = update.get('content')
                        delta_thought = (
                            content.get('text') if isinstance(content, dict) and isinstance(content.get('text'), str)
                            else content if isinstance(content, str) else ''
                        )
                        if delta_thought and self.on_thinking:
                            self.on_thinking(delta_thought)
                    elif kind in ('tool_call', 'tool_call_update'):
                        if not self.allow_tools:
                            allowed_ids = getattr(self, '_allowed_mcp_tool_ids', None)
                            if not (getattr(self, 'retrieval_bridge', None) and _is_memoweave_acp_tool_update(update, allowed_ids=allowed_ids)):
                                self.native_items += 1
                                self._cancel_active_turn()
                                raise ProtocolFailure('unexpected_native_item')
                        self.native_items += 1
                        call_id_hint = str(update.get('toolCallId') or update.get('id') or '')
                        prev_existing = next((s for s in self.tool_steps if call_id_hint and s['id'] == call_id_hint), None)
                        step = _summarize_acp_tool_call(update, prev_summary=prev_existing.get('summary', '') if prev_existing else '')
                        existing = prev_existing
                        if existing:
                            was_rejected = existing.get('status') == 'rejected'
                            existing.update(step)
                            if was_rejected:
                                existing['status'] = 'rejected'
                            step = dict(existing)
                        else:
                            self.tool_steps.append(step)
                        if self.on_activity:
                            self.on_activity(dict(step))
                    elif kind == 'usage_update':
                        used = update.get('used')
                        if isinstance(used, int) and used >= 0 and self.usage is None:
                            self.usage = {'inputTokens': used, 'outputTokens': 0}
                continue

            if msg.get('id') == self._prompt_id:
                if 'error' in msg:
                    err = msg['error'] or {}
                    err_msg = str(err.get('message') or '')
                    if _is_auth_error_text(err_msg):
                        raise ProtocolFailure('missing_authentication')
                    raise ProtocolFailure('turn_failed')
                result = msg.get('result') or {}
                usage = result.get('usage')
                if isinstance(usage, dict):
                    self.usage = {
                        'inputTokens': int(usage.get('inputTokens') or 0),
                        'outputTokens': int(usage.get('outputTokens') or 0),
                    }
                if result.get('stopReason') == 'cancelled':
                    raise ProtocolFailure('cancelled_ack_interrupted')
                final_text = ''.join(chunks)
                if not expect_json:
                    if len(final_text.encode('utf8')) > (512 << 10):
                        raise ProtocolFailure('invalid_final_size')
                    if final_text.strip():
                        return final_text.strip()
                    if self.rejected_approvals or any(s.get('status') == 'rejected' for s in self.tool_steps):
                        return '已拒绝执行该操作，未对本机文件或系统做任何更改。'
                    return '操作已完成。'
                if len(final_text.encode('utf8')) > (256 << 10):
                    raise ProtocolFailure('invalid_final_size')
                return _extract_json_object(final_text)

    def close(self):
        if self.closed:
            return
        self.closed = True
        pid = getattr(self.process, 'pid', None)
        if self.session_id and self.process.poll() is None:
            try:
                self._sequence += 1
                close_id = self._sequence
                self.send({
                    'jsonrpc': '2.0',
                    'id': close_id,
                    'method': 'session/close',
                    'params': {'sessionId': self.session_id},
                })
                end = time.monotonic() + 3.0
                while time.monotonic() < end:
                    msg = self._next_raw(end)
                    if msg is None:
                        continue
                    if 'method' not in msg and msg.get('id') == close_id:
                        break
            except (ProtocolFailure, OSError, ValueError):
                pass
        if self.process.poll() is None:
            stdin = getattr(self.process, 'stdin', None)
            if stdin is not None:
                try:
                    stdin.close()
                except (OSError, ValueError):
                    pass
                self.process.stdin = None
            try:
                self.process.wait(timeout=2.5)
            except (OSError, subprocess.TimeoutExpired):
                pass
        if self.process.poll() is None:
            try:
                self.process.terminate()
                self.process.wait(timeout=4)
            except (OSError, subprocess.TimeoutExpired):
                try:
                    self.process.kill()
                    self.process.wait(timeout=4)
                except (OSError, subprocess.TimeoutExpired):
                    pass
        self.process.close()
        if self.cleanup_ephemeral:
            _cleanup_agy_sessions(self._created_sessions, pid=pid, started_wall=self._started_wall)


def open_agy_acp(
    executable,
    cwd,
    *,
    live=lambda: True,
    allow_tools=False,
    execution_mode='read_only',
    on_activity=None,
    on_approval=None,
    on_delta=None,
    on_thinking=None,
    retrieval_bridge=None,
):
    version = agy_version(executable)
    server = AgyAcpServer(
        executable,
        cwd,
        live=live,
        allow_tools=allow_tools,
        execution_mode=execution_mode,
        on_activity=on_activity,
        on_approval=on_approval,
        on_delta=on_delta,
        on_thinking=on_thinking,
        retrieval_bridge=retrieval_bridge,
    )
    try:
        server.initialize(version)
        return server
    except BaseException:
        server.close()
        raise
