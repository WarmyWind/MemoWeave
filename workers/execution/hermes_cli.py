"""Allowlisted official Hermes Agent CLI (`hermes`) driver.

Uses only `hermes --version`, `hermes status`, `hermes auth list` (headers only,
never credential lines), `hermes chat --format stream-json --oneshot`, and
`hermes sessions delete --yes <id>`. Never reads `auth.json` or `config.yaml`
directly and never restarts or modifies a running `hermes gateway`.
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
import tempfile
import threading
import time

from agy_acp import (
    _extract_json_object,
    _format_permission_prompt,
    _is_memoweave_acp_permission,
    _is_memoweave_acp_tool_update,
    _summarize_acp_tool_call,
)
from codex_appserver import (
    ProtocolFailure,
    is_rate_limit_text,
    sanitize_error_detail,
    summarize_memoweave_tool_call,
)
from process_job import JobProcess, child_environment

BACKEND_ID = 'installed-hermes-cli-v1'
PROVIDER_ID = 'hermes'
MIN_SUPPORTED_VERSION = (1, 0, 0)
VALID_REASONING_LEVELS = frozenset({'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra'})
_ANSI_RE = re.compile(r'\x1b\[[0-9;?]*[ -/]*[@-~]')
_SESSION_LINE_RE = re.compile(r'^(?:Session|session_id)\s*:\s*([A-Za-z0-9_.:-]+)\s*$')
_AUTH_HEADER_RE = re.compile(r'^([a-z0-9][a-z0-9_.-]{0,63})\s+\(([1-9][0-9]*)\s+credentials?\)\s*:', re.I)
_PROVIDER_LABEL_MAP = {
    'google ai ultra plan': 'google-ai-ultra',
    'google ai ultra': 'google-ai-ultra',
    'gemini api key': 'gemini',
    'google / gemini': 'gemini',
    'google gemini': 'gemini',
    'chatgpt or codex subscription': 'openai-codex',
    'openai codex': 'openai-codex',
    'openai api': 'openai-api',
    'nous portal': 'nous',
    'anthropic': 'anthropic',
    'deepseek': 'deepseek',
    'openrouter': 'openrouter',
    'xai': 'xai',
    'xai / grok': 'xai',
    'qwen oauth': 'qwen-oauth',
    'qwen cloud': 'alibaba',
    'minimax': 'minimax',
    'minimax (china)': 'minimax-cn',
    'kimi / moonshot': 'kimi-coding',
    'kimi / moonshot (china)': 'kimi-coding-cn',
    'z.ai / glm': 'zai',
    'google vertex ai': 'vertex',
    'aws bedrock': 'bedrock',
    'azure foundry': 'azure-foundry',
    'lm studio': 'lmstudio',
    'ollama cloud': 'ollama-cloud',
    'nvidia nim': 'nvidia',
    'stepfun step plan': 'stepfun',
}
_EMPTY_MARKERS = frozenset({'', 'none', 'null', 'n/a', '-', 'unknown', '(unknown)', '(not set)', 'not set', 'not configured'})
_VERSION_CACHE_FILE = Path(tempfile.gettempdir()) / 'memoweave-hermes-version-cache.json'
_PROVIDER_PRESET_MODELS = {
    'google-ai-ultra': (
        ('gemini-4-neon', 'Gemini 4 Neon'),
        ('gemini-4-hydrogen', 'Gemini 4 Hydrogen'),
        ('gemini-4-carbon', 'Gemini 4 Carbon'),
        ('gemini-4-helium', 'Gemini 4 Helium'),
    ),
}


def _preset_models_for(provider, active_model):
    out = []
    seen = set()
    prov = (provider or '').strip()
    act = (active_model or '').strip()
    if prov and act:
        preset_map = dict(_PROVIDER_PRESET_MODELS.get(prov, ()))
        out.append({'provider': prov, 'id': act, 'label': preset_map.get(act, act)})
        seen.add((prov, act))
    for mid, label in _PROVIDER_PRESET_MODELS.get(prov, ()):
        if (prov, mid) not in seen:
            out.append({'provider': prov, 'id': mid, 'label': label})
            seen.add((prov, mid))
    return out


def _read_version_cache(exe):
    try:
        st = exe.stat()
        if not _VERSION_CACHE_FILE.is_file() or _VERSION_CACHE_FILE.stat().st_size > 16384:
            return None
        data = json.loads(_VERSION_CACHE_FILE.read_text(encoding='utf8'))
        entry = data.get(str(exe).lower()) if isinstance(data, dict) else None
        if (
            isinstance(entry, dict)
            and entry.get('mtime_ns') == st.st_mtime_ns
            and entry.get('size') == st.st_size
            and is_supported_hermes_version(entry.get('version'))
        ):
            return entry['version']
    except (OSError, ValueError):
        return None
    return None


def _write_version_cache(exe, version):
    try:
        st = exe.stat()
        data = {}
        if _VERSION_CACHE_FILE.is_file() and _VERSION_CACHE_FILE.stat().st_size <= 16384:
            loaded = json.loads(_VERSION_CACHE_FILE.read_text(encoding='utf8'))
            if isinstance(loaded, dict):
                data = loaded
        if len(data) > 32:
            data = {}
        data[str(exe).lower()] = {'mtime_ns': st.st_mtime_ns, 'size': st.st_size, 'version': version}
        _VERSION_CACHE_FILE.write_text(json.dumps(data, separators=(',', ':')), encoding='utf8')
    except (OSError, ValueError):
        pass


def is_supported_hermes_version(version):
    if not isinstance(version, str):
        return False
    m = re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)', version.strip())
    if not m:
        return False
    return (int(m[1]), int(m[2]), int(m[3])) >= MIN_SUPPORTED_VERSION


def _is_local_exe(path):
    return (
        path.is_absolute()
        and not str(path).startswith('\\\\')
        and path.is_file()
        and path.suffix.lower() == '.exe'
    )


def default_hermes_executable():
    found = shutil.which('hermes')
    if found:
        try:
            p = Path(found).resolve(strict=True)
            if _is_local_exe(p):
                return str(p)
        except OSError:
            pass
    for root_env, parts in (
        ('LOCALAPPDATA', ('hermes', 'bin', 'hermes.exe')),
        ('USERPROFILE', ('AppData', 'Local', 'hermes', 'bin', 'hermes.exe')),
    ):
        base = os.environ.get(root_env)
        if not base:
            continue
        try:
            p = Path(base).joinpath(*parts).resolve(strict=True)
            if _is_local_exe(p):
                return str(p)
        except OSError:
            continue
    return None


def _hermes_home():
    explicit = os.environ.get('HERMES_HOME')
    if explicit:
        p = Path(explicit)
        if p.is_absolute() and not str(p).startswith('\\\\'):
            return str(p)
    local = os.environ.get('LOCALAPPDATA')
    if local:
        p = Path(local) / 'hermes'
        if p.is_absolute() and not str(p).startswith('\\\\'):
            return str(p)
    profile = os.environ.get('USERPROFILE') or os.environ.get('HOME')
    if profile:
        p = Path(profile) / 'AppData' / 'Local' / 'hermes'
        if p.is_absolute() and not str(p).startswith('\\\\'):
            return str(p)
    return None


def _hermes_env(*, minimal=False):
    if minimal:
        env = {
            k: v for k, v in os.environ.items()
            if k.upper() in (
                'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'PATH', 'PATHEXT',
                'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'HOMEDRIVE', 'HOMEPATH', 'HERMES_HOME',
            )
        }
    else:
        env = child_environment()
    home = _hermes_home()
    if home and ('HERMES_HOME' in env or Path(home).is_dir()):
        env['HERMES_HOME'] = home
    env['PYTHONUTF8'] = '1'
    env['PYTHONIOENCODING'] = 'utf-8'
    env['NO_COLOR'] = '1'
    env.pop('MEMOWEAVE_RETRIEVAL_URL', None)
    env.pop('MEMOWEAVE_RETRIEVAL_TOKEN', None)
    return env


def executable_binding(executable):
    if not executable:
        raise ProtocolFailure('missing_executable')
    try:
        path = Path(executable).resolve(strict=True)
    except OSError:
        raise ProtocolFailure('missing_executable') from None
    if not _is_local_exe(path) or path.stat().st_size > 512 << 20:
        raise ProtocolFailure('invalid_executable')
    with path.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    return {'executable': str(path), 'executable_sha256': digest}


def bound_hermes_executable(binding=None):
    if binding is None:
        candidate = default_hermes_executable()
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


def _run_bounded(args, cwd, env, *, timeout=10.0, max_bytes=65536, max_processes=8, max_memory_mb=1024):
    proc = JobProcess(args, cwd, env, max_processes=max_processes, max_memory_mb=max_memory_mb)
    proc.stdin.close()
    try:
        out_chunks = []
        err_chunks = []
        t_out = threading.Thread(target=lambda: out_chunks.append(proc.stdout.read(max_bytes + 1)), daemon=True)
        t_err = threading.Thread(target=lambda: err_chunks.append(proc.stderr.read(8193)), daemon=True)
        t_out.start()
        t_err.start()
        deadline = time.monotonic() + timeout
        while proc.poll() is None and time.monotonic() < deadline:
            if out_chunks and len(out_chunks[0]) > max_bytes:
                break
            time.sleep(0.015)
        if proc.poll() is None:
            proc.kill()
        code = proc.wait(timeout=2)
        proc.terminate()
        t_out.join(timeout=1)
        t_err.join(timeout=1)
        raw_out = out_chunks[0] if out_chunks else b''
        raw_err = err_chunks[0] if err_chunks else b''
        if len(raw_out) > max_bytes:
            return code, '', ''
        return code, raw_out.decode('utf8', errors='replace'), raw_err.decode('utf8', errors='replace')
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2)
        proc.close()


def hermes_version(executable, *, use_cache=False):
    if not executable or not Path(executable).is_file():
        raise ProtocolFailure('missing_executable')
    exe = Path(executable).resolve(strict=True)
    if use_cache:
        cached = _read_version_cache(exe)
        if cached:
            return cached
    code, out, _ = _run_bounded(
        [str(exe), '--version'], str(exe.parent), _hermes_env(minimal=True),
        timeout=8.0, max_bytes=8192, max_processes=8, max_memory_mb=1024,
    )
    if code or not out:
        raise ProtocolFailure('incompatible_version')
    clean = _ANSI_RE.sub('', out)
    m = re.search(r'Hermes Agent v([0-9]+\.[0-9]+\.[0-9]+)', clean)
    if not m or not is_supported_hermes_version(m[1]):
        raise ProtocolFailure('incompatible_version')
    _write_version_cache(exe, m[1])
    return m[1]


def normalize_provider_label(label):
    text = _ANSI_RE.sub('', str(label or '')).strip()
    lower = text.lower()
    if lower in _EMPTY_MARKERS:
        return None
    if lower in _PROVIDER_LABEL_MAP:
        return _PROVIDER_LABEL_MAP[lower]
    if lower.startswith('xai grok oauth'):
        return 'xai-oauth'
    if lower.startswith('minimax (oauth'):
        return 'minimax-oauth'
    if re.fullmatch(r'[a-z0-9][a-z0-9_.-]{0,63}', lower):
        return lower
    slug = re.sub(r'[^a-z0-9]+', '-', lower).strip('-')
    return slug[:64] if slug else None


def parse_hermes_status(text):
    clean = _ANSI_RE.sub('', str(text or ''))
    model = None
    provider = None
    providers = []
    for raw_line in clean.splitlines():
        line = raw_line.strip()
        m_model = re.match(r'^Model:\s*(.+)$', line)
        if m_model and model is None:
            val = m_model[1].strip()
            if val.lower() not in _EMPTY_MARKERS:
                model = val
            continue
        m_prov = re.match(r'^Provider:\s*(.+)$', line)
        if m_prov and provider is None:
            provider = normalize_provider_label(m_prov[1])
            continue
        m_provs = re.match(r'^Providers:\s*(.+)$', line)
        if m_provs and not providers:
            for part in m_provs[1].split(','):
                slug = normalize_provider_label(part)
                if slug and slug not in providers:
                    providers.append(slug)
    return {'model': model, 'provider': provider, 'providers': providers}


def parse_hermes_auth_list_providers(text):
    """Extract only configured provider slugs from `hermes auth list` (never credential lines)."""
    clean = _ANSI_RE.sub('', str(text or ''))
    found = []
    for raw_line in clean.splitlines():
        m = _AUTH_HEADER_RE.match(raw_line.strip())
        if m:
            slug = m[1].lower()
            if slug not in found:
                found.append(slug)
    return found


def _normalize_reasoning(value):
    if value is None or value == '':
        return None
    if not isinstance(value, str):
        raise ProtocolFailure('invalid_reasoning_level')
    v = value.strip().lower()
    if v == 'off':
        v = 'none'
    if v not in VALID_REASONING_LEVELS:
        raise ProtocolFailure('invalid_reasoning_level')
    return v


def _is_auth_error_text(text):
    lower = str(text or '').lower()
    return any(tok in lower for tok in (
        'unauthenticated', 'not authenticated', 'not logged in', 'login required',
        'missing auth', 'missing credentials', 'credentials or agent init failed',
        'no api key', 'invalid api key', 'invalid_grant', 'token expired',
        'auth required', 'sign in', 'hermes setup', 'unauthorized', '401',
        'launch_credentials_unavailable',
    ))


def classify_auth_error(text):
    lower = str(text or '').lower()
    if any(tok in lower for tok in (
        'invalid_grant', 'token expired', 'auth expired', 'session expired',
        'oauth expired', 'expired', 'revoked', 'refresh failed', 're-login',
    )):
        return 'expired'
    if _is_auth_error_text(lower) or 'missing_authentication' in lower:
        return 'missing'
    return 'unknown'


def classify_hermes_auth_status(status_text, auth_list_text='', error_text=''):
    """Inspect only status keywords (never extracts or logs credential lines)."""
    combined = f'{_ANSI_RE.sub("", str(status_text or ""))} {_ANSI_RE.sub("", str(auth_list_text or ""))} {error_text or ""}'.lower()
    if any(tok in combined for tok in ('invalid_grant', 'token expired', '(expired)', 'status: expired', 'expired', 'revoked', 'refresh failed')):
        return 'expired', 'Hermes Agent 授权已过期，请重新登录后点击重新检测。'
    parsed = parse_hermes_status(status_text)
    provs = parsed.get('providers') or parse_hermes_auth_list_providers(auth_list_text)
    if parsed.get('provider') or provs:
        return 'ready', None
    if _is_auth_error_text(combined) or 'no credentials configured' in combined or 'not configured' in combined:
        return 'missing', 'Hermes Agent 尚未完成登录授权，请登录后点击重新检测。'
    return 'unknown', None


def _summarize_hermes_tool(tool_id, name, args, status):
    kind = str(name or 'tool')
    mw_summary = summarize_memoweave_tool_call(kind, args, None)
    if mw_summary:
        return {'id': str(tool_id or kind), 'kind': kind, 'summary': mw_summary[:280], 'status': status}
    if isinstance(args, str):
        try:
            args = json.loads(args)
        except ValueError:
            args = {'value': args}
    summary = ''
    if isinstance(args, dict):
        if kind == 'terminal' and args.get('command'):
            summary = f'执行命令: {sanitize_error_detail(args["command"], 160) or ""}'
        else:
            pat = next((sanitize_error_detail(args[k], 100) for k in ('pattern', 'query', 'glob', 'regex') if args.get(k)), '')
            tgt = next((sanitize_error_detail(args[k], 120) for k in ('path', 'file_path', 'file', 'dir', 'directory', 'target', 'url') if args.get(k)), '')
            if pat and tgt:
                summary = f'{kind}: {pat} ({tgt})'
            elif tgt:
                summary = f'{kind}: {tgt}'
            elif pat:
                summary = f'{kind}: {pat}'
    if not summary:
        summary = f'调用工具: {kind}'
    return {'id': str(tool_id or kind), 'kind': kind, 'summary': summary[:240], 'status': status}


def _parse_usage(tokens):
    if not isinstance(tokens, dict):
        return None
    inp = tokens.get('input', tokens.get('input_tokens', tokens.get('inputTokens')))
    out = tokens.get('output', tokens.get('output_tokens', tokens.get('outputTokens')))
    if inp is None and out is None:
        return None
    usage = {'inputTokens': int(inp or 0), 'outputTokens': int(out or 0)}
    tot = tokens.get('total', tokens.get('total_tokens'))
    if tot is not None:
        usage['totalTokens'] = int(tot or 0)
    cr = tokens.get('cache_read', tokens.get('cache_read_tokens'))
    if cr is not None:
        usage['cacheReadTokens'] = int(cr or 0)
    cw = tokens.get('cache_write', tokens.get('cache_write_tokens'))
    if cw is not None:
        usage['cacheWriteTokens'] = int(cw or 0)
    return usage


class HermesServer:
    def __init__(
        self,
        executable,
        cwd,
        *,
        live=lambda: True,
        allow_tools=False,
        execution_mode='read_only',
        provider=None,
        model=None,
        reasoning=None,
        max_turns=8,
        safe_mode=False,
        on_activity=None,
        on_approval=None,
        on_delta=None,
        on_thinking=None,
        cleanup_ephemeral=True,
        retrieval_bridge=None,
    ):
        if execution_mode not in ('read_only', 'request_approval', 'full_access'):
            raise ProtocolFailure('invalid_execution_mode')
        self.executable = str(Path(executable).resolve(strict=True))
        self.cwd = str(Path(cwd).resolve(strict=True))
        self.live = live
        self.allow_tools = bool(allow_tools) and execution_mode != 'read_only'
        self.execution_mode = execution_mode
        self.retrieval_bridge = retrieval_bridge if isinstance(retrieval_bridge, dict) else None
        self._allowed_mcp_tool_ids = set()
        self.requested_provider = normalize_provider_label(provider) if provider else None
        self.requested_model = (model or '').strip() or None
        self.requested_reasoning = _normalize_reasoning(reasoning)
        self.max_turns = max(1, int(max_turns))
        self.safe_mode = bool(safe_mode)
        self.on_activity = on_activity
        self.on_approval = on_approval
        self.on_delta = on_delta
        self.on_thinking = on_thinking
        self.auth_status = 'unknown'
        self.auth_hint = None
        self.cleanup_ephemeral = bool(cleanup_ephemeral)
        self.turn_sent = False
        self.closed = False
        self.harness_version = None
        self.protocol_sha256 = None
        self.configuration_sha256 = None
        self.session_id = None
        self.provider = None
        self.model = None
        self.reasoning = None
        self._status = None
        self.native_items = 0
        self.usage = None
        self.tool_steps = []
        self.rejected_approvals = []
        self.process = None
        self.messages = None
        self._acp_mode = False
        self._acp_seq = 0
        self._acp_prompt_id = None
        self._acp_pending = deque()
        self._approval_wait_seconds = 0.0
        self._stderr_thread = None
        self._stderr_tail = deque(maxlen=12)
        self._usage_dir = None
        self._usage_path = None
        self._last_error = ''
        self._session_lock = threading.Lock()

    def _record_session_id(self, value):
        sid = str(value or '').strip()
        if sid and re.fullmatch(r'[A-Za-z0-9_.:-]{4,160}', sid):
            with self._session_lock:
                self.session_id = sid

    def initialize(self, harness_version, *, fast_turn=False):
        self.harness_version = harness_version
        if not self.live():
            raise ProtocolFailure('cancelled_before_model_send')
        if fast_turn and self.requested_provider and self.requested_model:
            status = {
                'model': self.requested_model,
                'provider': self.requested_provider,
                'providers': [self.requested_provider],
            }
        else:
            env = _hermes_env(minimal=False)
            code, out, err = _run_bounded(
                [self.executable, 'status'], self.cwd, env,
                timeout=12.0, max_bytes=65536, max_processes=12, max_memory_mb=1024,
            )
            if code and _is_auth_error_text(out + ' ' + err):
                self.auth_status, self.auth_hint = classify_hermes_auth_status(out, '', err)
                raise ProtocolFailure('missing_authentication', err or out)
            if code and not out.strip():
                raise ProtocolFailure('status_probe_failed')
            status = parse_hermes_status(out)
            aout = ''
            if not status['providers'] and not status['provider']:
                acode, aout, _ = _run_bounded(
                    [self.executable, 'auth', 'list'], self.cwd, env,
                    timeout=10.0, max_bytes=65536, max_processes=12, max_memory_mb=1024,
                )
                if acode == 0:
                    status['providers'] = parse_hermes_auth_list_providers(aout)
            self.auth_status, self.auth_hint = classify_hermes_auth_status(out, aout, err)
        self._status = status
        canonical = {
            'backend_id': BACKEND_ID,
            'harness_version': self.harness_version,
            'protocol': 'hermes-stream-json-v1',
        }
        self.protocol_sha256 = hashlib.sha256(
            json.dumps(canonical, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf8')
        ).hexdigest()
        return status

    def start_thread(self, cwd, *, mode='read_only', provider=None, model=None, reasoning=None):
        if mode not in ('read_only', 'request_approval', 'full_access'):
            raise ProtocolFailure('invalid_execution_mode')
        self.cwd = str(Path(cwd).resolve(strict=True))
        status = self._status if isinstance(self._status, dict) else self.initialize(self.harness_version or '1.0.0')
        chosen_provider = normalize_provider_label(provider) if provider else (
            self.requested_provider or status.get('provider') or (status['providers'][0] if status.get('providers') else None)
        )
        chosen_model = (model or '').strip() or self.requested_model or status.get('model')
        if not chosen_provider or not chosen_model:
            raise ProtocolFailure('missing_authentication')
        chosen_reasoning = _normalize_reasoning(reasoning) if reasoning not in (None, '') else self.requested_reasoning
        self.provider = chosen_provider
        self.model = chosen_model
        self.reasoning = chosen_reasoning
        env = _hermes_env(minimal=False)
        routing_env = {
            k: v for k, v in env.items()
            if k.upper() in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY', 'HERMES_HOME')
        }
        self.configuration_sha256 = hashlib.sha256(
            json.dumps(
                {
                    'provider': chosen_provider,
                    'model': chosen_model,
                    'reasoning': chosen_reasoning,
                    'routing_environment': routing_env,
                },
                ensure_ascii=False, sort_keys=True, separators=(',', ':'),
            ).encode('utf8')
        ).hexdigest()
        return {
            'backend_id': BACKEND_ID,
            'harness_version': self.harness_version,
            'protocol_sha256': self.protocol_sha256,
            'model_provider': chosen_provider,
            'model': chosen_model,
            'reasoning': chosen_reasoning,
            'available_providers': list(status.get('providers') or ([chosen_provider] if chosen_provider else [])),
            'available_models': _preset_models_for(chosen_provider, chosen_model),
            'data_route': {'kind': 'external', 'provider_id': chosen_provider},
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

    def _use_acp_transport(self):
        return self.retrieval_bridge is not None

    def _mcp_servers_spec(self):
        if not self.retrieval_bridge:
            return []
        mcp_script = Path(__file__).resolve().parent / 'memoweave_mcp.py'
        if not mcp_script.is_file():
            return []
        return [{
            'name': 'memoweave_kb',
            'command': sys.executable,
            'args': ['-B', '-X', 'utf8', '-u', str(mcp_script)],
            'env': [
                {'name': 'PYTHONDONTWRITEBYTECODE', 'value': '1'},
                {'name': 'MEMOWEAVE_RETRIEVAL_URL', 'value': str(self.retrieval_bridge['url'])},
                {'name': 'MEMOWEAVE_RETRIEVAL_TOKEN', 'value': str(self.retrieval_bridge['token'])},
            ],
        }]

    def _build_acp_args(self):
        if not self.provider or not self.model:
            raise ProtocolFailure('missing_session_configuration')
        args = [self.executable]
        if self.safe_mode:
            args.append('--safe-mode')
        else:
            # Never pass `--ignore-user-config` to `hermes acp` when MCP servers are attached:
            # it forces managed_worker mode with `authority=None` -> `AuthorityRefusal`.
            # Keep `--ignore-rules` so user rules/memory/soul remain isolated.
            if not self._mcp_servers_spec():
                args.append('--ignore-user-config')
            args.append('--ignore-rules')
        args.extend(['--provider', self.provider, '-m', self.model])
        if self.reasoning:
            args.extend(['--reasoning', self.reasoning])
        if self.execution_mode == 'full_access':
            args.append('--yolo')
        args.append('acp')
        return args

    def _build_acp_env(self):
        env = _hermes_env(minimal=False)
        if self.safe_mode:
            env['HERMES_SAFE_MODE'] = '1'
        else:
            if self._mcp_servers_spec():
                env.pop('HERMES_IGNORE_USER_CONFIG', None)
            else:
                env['HERMES_IGNORE_USER_CONFIG'] = '1'
            env['HERMES_IGNORE_RULES'] = '1'
        env['HERMES_MODEL'] = self.model
        env['HERMES_INFERENCE_PROVIDER'] = self.provider
        if self.execution_mode == 'full_access':
            env['HERMES_YOLO_MODE'] = '1'
        else:
            env.pop('HERMES_YOLO_MODE', None)
        return env

    def _build_chat_args(self):
        if not self.provider or not self.model:
            raise ProtocolFailure('missing_session_configuration')
        args = [self.executable]
        if self._usage_path:
            args.extend(['--usage-file', self._usage_path])
        # `--no-restore-cwd` is rejected by Hermes gateway stream-json transport;
        # use `--in <cwd>` instead per hermes_cli/gateway_chat.py.
        args.extend([
            'chat', '--query-file', '-', '--oneshot',
            '--format', 'stream-json', '--quiet',
            '--source', 'tool', '--in', self.cwd,
        ])
        # `--safe-mode` disables `kind: model-provider` plugins (e.g. `google-ai-ultra`),
        # so default to `--ignore-user-config --ignore-rules` to keep auth/plugins intact.
        if self.safe_mode:
            args.append('--safe-mode')
        else:
            args.extend(['--ignore-user-config', '--ignore-rules'])
        args.extend(['--provider', self.provider, '-m', self.model, '--max-turns', str(self.max_turns)])
        if self.reasoning:
            args.extend(['--reasoning', self.reasoning])
        if not self.allow_tools:
            args.extend(['-t', ''])
        elif self.execution_mode == 'full_access':
            args.extend(['-t', 'file,terminal', '--yolo'])
        else:
            args.extend(['-t', 'file'])
        return args

    def _acp_send(self, payload):
        try:
            self.process.stdin.write(json.dumps(payload, ensure_ascii=False).encode('utf8') + b'\n')
            self.process.stdin.flush()
        except (OSError, ValueError):
            raise ProtocolFailure('connection_closed') from None

    def _acp_next_raw(self, deadline):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ProtocolFailure('timeout', ' '.join(self._stderr_tail) or 'acp timed out')
        try:
            msg = self.messages.get(timeout=min(0.15, remaining))
        except queue.Empty:
            return None
        if msg.get('_protocol_failure'):
            self._terminate_process()
            raise ProtocolFailure('invalid_protocol', 'malformed or oversized acp frame')
        if msg.get('_closed'):
            tail = ' '.join(self._stderr_tail)
            if _is_auth_error_text(tail):
                raise ProtocolFailure('missing_authentication', tail)
            if is_rate_limit_text(tail):
                raise ProtocolFailure('rate_limited', tail)
            raise ProtocolFailure('connection_closed', tail or 'hermes acp exited unexpectedly')
        return msg

    def _acp_request(self, method, params, timeout=25.0):
        self._acp_seq += 1
        req_id = self._acp_seq
        self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'method': method, 'params': params})
        deadline = time.monotonic() + timeout
        deferred = []
        while True:
            if not self.live():
                raise ProtocolFailure('cancelled_before_model_send')
            msg = self._acp_next_raw(deadline)
            if msg is None:
                continue
            if 'method' not in msg and msg.get('id') == req_id:
                for item in deferred:
                    self._acp_pending.append(item)
                if 'error' in msg:
                    err = msg['error'] or {}
                    err_msg = str(err.get('message') or '') + ' ' + str((err.get('data') or {}).get('details') or '')
                    if _is_auth_error_text(err_msg):
                        raise ProtocolFailure('missing_authentication', err_msg)
                    raise ProtocolFailure('rpc_rejected_' + method.replace('/', '_'), err_msg.strip())
                res = msg.get('result')
                return res if isinstance(res, dict) else {}
            deferred.append(msg)

    def _spawn_io_threads(self):
        out_stream = self.process.stdout
        msg_queue = self.messages

        def reader():
            try:
                while True:
                    line = out_stream.readline((4 << 20) + 1)
                    if not line:
                        break
                    if len(line) > 4 << 20:
                        raise ValueError()
                    raw = line.rstrip(b'\r\n').decode('utf8', errors='replace')
                    if not raw:
                        continue
                    try:
                        msg = json.loads(raw)
                    except ValueError:
                        continue
                    if isinstance(msg, dict):
                        msg_queue.put(msg)
            except (ValueError, OSError):
                msg_queue.put({'_protocol_failure': True})
            finally:
                msg_queue.put({'_closed': True})

        threading.Thread(target=reader, daemon=True).start()
        err_stream = self.process.stderr

        def drain():
            try:
                for line in iter(lambda: err_stream.readline(4096), b''):
                    txt = _ANSI_RE.sub('', line.decode('utf8', errors='replace')).strip()
                    if not txt:
                        continue
                    m_sid = _SESSION_LINE_RE.match(txt)
                    if m_sid:
                        self._record_session_id(m_sid[1])
                        continue
                    self._stderr_tail.append(txt[:240])
            except (OSError, ValueError):
                pass

        self._stderr_thread = threading.Thread(target=drain, daemon=True)
        self._stderr_thread.start()

    def _start_acp_turn(self, text):
        self._acp_mode = True
        self._acp_seq = 0
        self._acp_pending.clear()
        self._allowed_mcp_tool_ids.clear()
        self.messages = queue.Queue(maxsize=4096)
        self.process = JobProcess(
            self._build_acp_args(), self.cwd, self._build_acp_env(),
            max_processes=24, max_memory_mb=4096,
        )
        self._spawn_io_threads()
        init_res = self._acp_request('initialize', {
            'protocolVersion': 1, 'clientCapabilities': {},
            'clientInfo': {'name': 'memoweave', 'version': '0.1.0'},
        }, timeout=20.0)
        if init_res.get('protocolVersion') != 1:
            raise ProtocolFailure('incompatible_protocol')
        new_res = self._acp_request('session/new', {
            'cwd': self.cwd, 'mcpServers': self._mcp_servers_spec(),
        }, timeout=30.0)
        sid = new_res.get('sessionId')
        if not sid:
            raise ProtocolFailure('missing_session_id')
        self._record_session_id(sid)
        desired_model_id = f'{self.provider}:{self.model}'
        current_model_id = (new_res.get('models') or {}).get('currentModelId') if isinstance(new_res.get('models'), dict) else None
        if desired_model_id and current_model_id != desired_model_id:
            try:
                self._acp_request('session/set_config_option', {
                    'sessionId': str(sid), 'configId': 'model', 'value': desired_model_id,
                }, timeout=10.0)
            except ProtocolFailure:
                pass
        if self.execution_mode == 'full_access':
            target_mode = 'dont_ask'
        elif self.execution_mode == 'read_only' or not self.allow_tools:
            target_mode = 'plan'
        else:
            target_mode = 'default'
        try:
            self._acp_request('session/set_mode', {'sessionId': str(sid), 'modeId': target_mode}, timeout=10.0)
        except ProtocolFailure as exc:
            if self.execution_mode == 'read_only' or not self.allow_tools:
                raise ProtocolFailure(
                    'read_only_mode_unavailable',
                    f'Hermes ACP refused read-only plan mode ({exc.detail or exc.code})',
                ) from None
            raise
        if self.reasoning:
            try:
                self._acp_request('session/set_config_option', {
                    'sessionId': str(sid), 'configId': 'reasoning_effort', 'value': self.reasoning,
                }, timeout=10.0)
            except ProtocolFailure:
                pass
        self._acp_seq += 1
        self._acp_prompt_id = self._acp_seq
        self.turn_sent = True
        self._acp_send({
            'jsonrpc': '2.0', 'id': self._acp_prompt_id, 'method': 'session/prompt',
            'params': {'sessionId': str(sid), 'prompt': [{'type': 'text', 'text': str(text)}]},
        })

    def start_turn(self, text, schema=None):
        if not self.provider or not self.model:
            raise ProtocolFailure('missing_session_configuration')
        if not self.live():
            raise ProtocolFailure('cancelled_before_model_send')
        if self._use_acp_transport():
            self._start_acp_turn(text)
            return
        self._usage_dir = tempfile.mkdtemp(prefix='MemoWeave-hermes-usage-')
        self._usage_path = str(Path(self._usage_dir) / 'usage.json')
        args = self._build_chat_args()
        self.turn_sent = True
        self.messages = queue.Queue(maxsize=4096)
        env = _hermes_env(minimal=False)
        self.process = JobProcess(
            args, self.cwd, env,
            max_processes=24 if self.allow_tools else 12,
            max_memory_mb=4096 if self.allow_tools else 2048,
        )
        self._spawn_io_threads()
        try:
            self.process.stdin.write(str(text).encode('utf8'))
            self.process.stdin.flush()
            self.process.stdin.close()
            self.process.stdin = None
        except (OSError, ValueError):
            raise ProtocolFailure('connection_closed') from None

    def _read_usage_file(self):
        if not self._usage_path:
            return
        try:
            p = Path(self._usage_path)
            if not p.is_file() or p.stat().st_size > 256 << 10:
                return
            data = json.loads(p.read_text(encoding='utf8'))
        except (OSError, ValueError):
            return
        if not isinstance(data, dict):
            return
        if data.get('session_id'):
            self._record_session_id(data['session_id'])
        if self.usage is None:
            parsed = _parse_usage(data)
            if parsed:
                self.usage = parsed

    def _terminate_process(self):
        proc = self.process
        if proc is None:
            return
        stdin = getattr(proc, 'stdin', None)
        if stdin is not None:
            try:
                stdin.close()
            except (OSError, ValueError):
                pass
            proc.stdin = None
        try:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=3.0)
        except (OSError, subprocess.TimeoutExpired):
            try:
                proc.kill()
                proc.wait(timeout=3.0)
            except (OSError, subprocess.TimeoutExpired):
                pass

    def _upsert_tool_step(self, step):
        existing = next((s for s in self.tool_steps if step['id'] and s['id'] == step['id']), None)
        if existing:
            existing.update(step)
            step = dict(existing)
        else:
            self.tool_steps.append(step)
        if self.on_activity:
            self.on_activity(dict(step))

    def _handle_acp_permission(self, message):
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
                self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': allow_opt}}})
                return
            self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})
            raise ProtocolFailure('unexpected_server_request')
        summary, details = _format_permission_prompt(params)
        if self.execution_mode == 'full_access':
            approved = True
        elif self.on_approval:
            t0 = time.monotonic()
            approved = bool(self.on_approval(str(req_id), 'session/request_permission', summary, details))
            self._approval_wait_seconds += max(0.0, time.monotonic() - t0)
        else:
            approved = False
        if not self.live():
            self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})
            return
        if approved and allow_opt:
            self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': allow_opt}}})
            return
        self.rejected_approvals.append(str(req_id))
        tc = params.get('toolCall') if isinstance(params.get('toolCall'), dict) else {}
        call_id = str(tc.get('toolCallId') or req_id)
        self._upsert_tool_step({'id': call_id, 'kind': str(tc.get('kind') or 'command'), 'summary': summary, 'status': 'rejected'})
        if reject_opt:
            self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'selected', 'optionId': reject_opt}}})
        else:
            self._acp_send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': {'outcome': 'cancelled'}}})

    def _cancel_acp_turn(self):
        with self._session_lock:
            sid = self.session_id
        if sid:
            try:
                self._acp_send({'jsonrpc': '2.0', 'method': 'session/cancel', 'params': {'sessionId': sid}})
            except ProtocolFailure:
                pass
        self._terminate_process()

    def _wait_acp_turn(self, timeout=300, expect_json=False):
        deadline = time.monotonic() + timeout
        chunks = []
        while True:
            if not self.live():
                self._cancel_acp_turn()
                raise ProtocolFailure('cancelled_ack_interrupted')
            msg = self._acp_pending.popleft() if self._acp_pending else self._acp_next_raw(deadline)
            if msg is None:
                continue
            if self._approval_wait_seconds > 0:
                deadline += self._approval_wait_seconds
                self._approval_wait_seconds = 0.0
            method = msg.get('method')
            if method:
                if 'id' in msg:
                    if method == 'session/request_permission':
                        self._handle_acp_permission(msg)
                    else:
                        self._acp_send({'jsonrpc': '2.0', 'id': msg['id'], 'error': {'code': -32601, 'message': 'Unsupported'}})
                    continue
                if method == 'session/update':
                    update = (msg.get('params') or {}).get('update') or {}
                    kind = update.get('sessionUpdate')
                    if kind == 'agent_message_chunk':
                        content = update.get('content')
                        if isinstance(content, dict) and content.get('type') == 'text' and isinstance(content.get('text'), str):
                            delta = content['text']
                            chunks.append(delta)
                            if not expect_json and self.on_delta and delta:
                                self.on_delta(delta)
                    elif kind == 'agent_thought_chunk':
                        content = update.get('content')
                        delta = (
                            content.get('text') if isinstance(content, dict) and isinstance(content.get('text'), str)
                            else content if isinstance(content, str) else ''
                        )
                        if delta and self.on_thinking:
                            self.on_thinking(delta)
                    elif kind in ('tool_call', 'tool_call_update'):
                        if not getattr(self, 'allow_tools', False):
                            allowed_ids = getattr(self, '_allowed_mcp_tool_ids', None)
                            if not (getattr(self, 'retrieval_bridge', None) and _is_memoweave_acp_tool_update(update, allowed_ids=allowed_ids)):
                                self.native_items += 1
                                self._cancel_acp_turn()
                                raise ProtocolFailure('unexpected_native_item')
                        self.native_items += 1
                        step = _summarize_acp_tool_call(update)
                        existing = next((s for s in self.tool_steps if step['id'] and s['id'] == step['id']), None)
                        if existing and existing.get('status') == 'rejected':
                            step['status'] = 'rejected'
                        self._upsert_tool_step(step)
                    elif kind == 'usage_update':
                        parsed = _parse_usage(update)
                        if parsed is not None:
                            self.usage = parsed
                continue
            if msg.get('id') == self._acp_prompt_id:
                if 'error' in msg:
                    err = msg['error'] or {}
                    detail = (str(err.get('message') or '') + ' ' + str((err.get('data') or {}).get('details') or '')).strip()
                    streamed_err = ''.join(chunks).strip()
                    combined = f'{detail} {streamed_err}'.strip()
                    best_detail = streamed_err or detail or 'hermes acp prompt failed'
                    if _is_auth_error_text(combined) or 'no llm provider configured' in combined.lower():
                        raise ProtocolFailure('missing_authentication', best_detail[:400])
                    if is_rate_limit_text(combined):
                        raise ProtocolFailure('rate_limited', best_detail[:400])
                    raise ProtocolFailure('turn_failed', best_detail[:400])
                res = msg.get('result') if isinstance(msg.get('result'), dict) else {}
                parsed = _parse_usage(res.get('usage'))
                if parsed is not None:
                    self.usage = parsed
                if res.get('stopReason') == 'cancelled' or not self.live():
                    raise ProtocolFailure('cancelled_ack_interrupted')
                final_text = ''.join(chunks)
                if not expect_json:
                    if len(final_text.encode('utf8')) > (512 << 10):
                        raise ProtocolFailure('invalid_final_size')
                    return final_text.strip() if final_text.strip() else '操作已完成。'
                return _extract_json_object(final_text)

    def wait_turn(self, timeout=300, expect_json=True):
        if self.messages is None:
            raise ProtocolFailure('missing_active_turn')
        if self._acp_mode:
            return self._wait_acp_turn(timeout=timeout, expect_json=expect_json)
        deadline = time.monotonic() + timeout
        chunks = []
        while True:
            if not self.live():
                self._terminate_process()
                raise ProtocolFailure('cancelled_ack_interrupted')
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self._terminate_process()
                raise ProtocolFailure('timeout', ' '.join(self._stderr_tail) or f'turn timed out after {int(timeout)}s')
            try:
                msg = self.messages.get(timeout=min(0.15, remaining))
            except queue.Empty:
                continue
            if msg.get('_protocol_failure'):
                self._terminate_process()
                raise ProtocolFailure('invalid_protocol', 'malformed or oversized stream-json frame')
            if msg.get('_closed'):
                self._read_usage_file()
                if not self.live():
                    raise ProtocolFailure('cancelled_ack_interrupted')
                tail = ' '.join(self._stderr_tail)
                if _is_auth_error_text(tail):
                    raise ProtocolFailure('missing_authentication', tail)
                if is_rate_limit_text(tail):
                    raise ProtocolFailure('rate_limited', tail)
                raise ProtocolFailure('connection_closed', tail or 'hermes process exited unexpectedly')
            mtype = msg.get('type')
            if mtype == 'system':
                if msg.get('session_id'):
                    self._record_session_id(msg['session_id'])
                continue
            if mtype == 'text':
                delta = msg.get('text')
                if isinstance(delta, str) and delta:
                    chunks.append(delta)
                    if not expect_json and self.on_delta:
                        self.on_delta(delta)
                continue
            if mtype in ('thinking', 'reasoning'):
                delta = msg.get('text') if isinstance(msg.get('text'), str) else msg.get('delta')
                if isinstance(delta, str) and delta and self.on_thinking:
                    self.on_thinking(delta)
                continue
            if mtype == 'tool_use':
                if not self.allow_tools:
                    self.native_items += 1
                    self._terminate_process()
                    raise ProtocolFailure('unexpected_native_item')
                self.native_items += 1
                step = _summarize_hermes_tool(
                    msg.get('tool_call_id'), msg.get('name'), msg.get('input'), 'running',
                )
                self._upsert_tool_step(step)
                continue
            if mtype == 'tool_result':
                if not self.allow_tools:
                    self.native_items += 1
                    self._terminate_process()
                    raise ProtocolFailure('unexpected_native_item')
                status = 'failed' if msg.get('is_error') else 'completed'
                step_id = str(msg.get('tool_call_id') or msg.get('name') or 'tool')
                existing = next((s for s in self.tool_steps if s['id'] == step_id), None)
                if existing:
                    existing['status'] = status
                    if self.on_activity:
                        self.on_activity(dict(existing))
                else:
                    self._upsert_tool_step(_summarize_hermes_tool(step_id, msg.get('name'), None, status))
                continue
            if mtype == 'result':
                if msg.get('session_id'):
                    self._record_session_id(msg['session_id'])
                parsed_usage = _parse_usage(msg.get('tokens'))
                if parsed_usage is not None:
                    self.usage = parsed_usage
                self._read_usage_file()
                exit_code = int(msg.get('exit_code') or 0)
                err_text = str(msg.get('error') or '')
                result_text = str(msg.get('text') or '')
                if err_text:
                    self._last_error = err_text[:400]
                elif exit_code != 0 and result_text:
                    self._last_error = result_text[:400]
                if exit_code == 130 or not self.live():
                    raise ProtocolFailure('cancelled_ack_interrupted')
                if exit_code == 3:
                    raise ProtocolFailure('approval_required')
                if exit_code != 0 or err_text:
                    combined = err_text + ' ' + result_text + ' ' + ' '.join(self._stderr_tail)
                    detail = self._last_error or combined
                    if _is_auth_error_text(combined):
                        raise ProtocolFailure('missing_authentication', detail)
                    if is_rate_limit_text(combined):
                        raise ProtocolFailure('rate_limited', detail)
                    raise ProtocolFailure('turn_failed', detail)
                streamed = ''.join(chunks)
                final_text = result_text if (msg.get('replay_gap') or not streamed.strip()) else streamed
                if not expect_json:
                    if len(final_text.encode('utf8')) > (512 << 10):
                        raise ProtocolFailure('invalid_final_size')
                    return final_text.strip() if final_text.strip() else '操作已完成。'
                if len(final_text.encode('utf8')) > (256 << 10):
                    raise ProtocolFailure('invalid_final_size')
                try:
                    return _extract_json_object(final_text)
                except ProtocolFailure:
                    if result_text and result_text != final_text:
                        return _extract_json_object(result_text)
                    raise

    def close(self):
        if self.closed:
            return
        self.closed = True
        if self.process is not None:
            if self.process.poll() is None:
                stdin = getattr(self.process, 'stdin', None)
                if stdin is not None:
                    try:
                        stdin.close()
                    except (OSError, ValueError):
                        pass
                    self.process.stdin = None
                try:
                    self.process.wait(timeout=2.0)
                except (OSError, subprocess.TimeoutExpired):
                    pass
            if self.process.poll() is None:
                try:
                    self.process.terminate()
                    self.process.wait(timeout=4.0)
                except (OSError, subprocess.TimeoutExpired):
                    try:
                        self.process.kill()
                        self.process.wait(timeout=4.0)
                    except (OSError, subprocess.TimeoutExpired):
                        pass
            self.process.close()
            self.process = None
        if self._stderr_thread is not None:
            self._stderr_thread.join(timeout=0.5)
            self._stderr_thread = None
        self._read_usage_file()
        if self._usage_dir:
            shutil.rmtree(self._usage_dir, ignore_errors=True)
            self._usage_dir = None
            self._usage_path = None
        with self._session_lock:
            sid = self.session_id
        if self.cleanup_ephemeral and sid:
            try:
                cwd = self.cwd if Path(self.cwd).is_dir() else str(Path(self.executable).parent)
                env = _hermes_env(minimal=False)
                dcode, dout, derr = _run_bounded(
                    [self.executable, 'sessions', 'delete', '--yes', sid],
                    cwd, env, timeout=12.0, max_bytes=16384, max_processes=12, max_memory_mb=1024,
                )
                if dcode and 'discard' in (dout + ' ' + derr).lower():
                    _run_bounded(
                        [self.executable, 'sessions', 'discard', '--yes', sid],
                        cwd, env, timeout=12.0, max_bytes=16384, max_processes=12, max_memory_mb=1024,
                    )
                    _run_bounded(
                        [self.executable, 'sessions', 'delete', '--yes', sid],
                        cwd, env, timeout=12.0, max_bytes=16384, max_processes=12, max_memory_mb=1024,
                    )
            except (OSError, subprocess.SubprocessError):
                pass


def open_hermes(
    executable,
    cwd,
    *,
    live=lambda: True,
    allow_tools=False,
    execution_mode='read_only',
    provider=None,
    model=None,
    reasoning=None,
    max_turns=8,
    safe_mode=False,
    on_activity=None,
    on_approval=None,
    on_delta=None,
    on_thinking=None,
    cleanup_ephemeral=True,
    version=None,
    fast_turn=False,
    retrieval_bridge=None,
):
    use_fast = bool(fast_turn and provider and model)
    if version is not None and is_supported_hermes_version(version):
        resolved_version = version.strip()
    else:
        resolved_version = hermes_version(executable, use_cache=use_fast)
    server = HermesServer(
        executable,
        cwd,
        live=live,
        allow_tools=allow_tools,
        execution_mode=execution_mode,
        provider=provider,
        model=model,
        reasoning=reasoning,
        max_turns=max_turns,
        safe_mode=safe_mode,
        on_activity=on_activity,
        on_approval=on_approval,
        on_delta=on_delta,
        on_thinking=on_thinking,
        cleanup_ephemeral=cleanup_ephemeral,
        retrieval_bridge=retrieval_bridge,
    )
    try:
        server.initialize(resolved_version, fast_turn=use_fast)
        return server
    except BaseException:
        server.close()
        raise
