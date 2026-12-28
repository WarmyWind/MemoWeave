"""Allowlisted official Pi CLI (`pi --mode rpc`) stdio driver.

Communicates strictly over Pi's official LF-delimited JSONL RPC protocol with
`--no-session` and `--no-extensions`. Never reads credential files directly or
persists RPC/stderr payloads.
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
import threading
import time

from agy_acp import _extract_json_object, _is_memoweave_acp_name
from codex_appserver import (
    ProtocolFailure,
    is_rate_limit_text,
    sanitize_error_detail,
    summarize_memoweave_tool_call,
    summarize_memoweave_tool_output,
)
from process_job import JobProcess, child_environment

BACKEND_ID = 'installed-pi-rpc-v1'
PROVIDER_ID = 'pi'
MIN_SUPPORTED_VERSION = (0, 50, 0)
MIN_NODE_VERSION = (22, 19, 0)
VALID_THINKING_LEVELS = frozenset({'off', 'minimal', 'low', 'medium', 'high', 'xhigh'})
_SCRIPT_SUFFIXES = ('.js', '.mjs', '.cjs')
_SHIM_SUFFIXES = ('.cmd', '.ps1')
_PKG_REL = ('node_modules', '@earendil-works', 'pi-coding-agent')
_CLI_REL = (*_PKG_REL, 'dist', 'cli.js')
_CLI_RELS = (
    (*_PKG_REL, 'dist', 'bundle', 'cli.js'),
    _CLI_REL,
)
_NODE_VERSION_CACHE = {}


def is_supported_pi_version(version):
    if not isinstance(version, str):
        return False
    m = re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+][0-9A-Za-z.-]+)?', version.strip())
    if not m:
        return False
    return (int(m[1]), int(m[2]), int(m[3])) >= MIN_SUPPORTED_VERSION


def _is_local_file(path):
    return (
        path.is_absolute()
        and not str(path).startswith('\\\\')
        and path.is_file()
    )


def _node_version(node_path):
    key = str(node_path).lower()
    if key in _NODE_VERSION_CACHE:
        return _NODE_VERSION_CACHE[key]
    version = None
    try:
        flags = 0x08000000 if os.name == 'nt' else 0
        proc = subprocess.run(
            [str(node_path), '-v'],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=3.0,
            creationflags=flags,
            check=False,
        )
        if proc.returncode == 0:
            text = (proc.stdout or b'').decode('utf8', errors='replace').strip()
            m = re.match(r'v?([0-9]+)\.([0-9]+)\.([0-9]+)', text)
            if m:
                version = (int(m[1]), int(m[2]), int(m[3]))
    except (OSError, subprocess.SubprocessError):
        version = None
    _NODE_VERSION_CACHE[key] = version
    return version


def _find_node_executable(near_dir=None):
    candidates = []
    env_node = (os.environ.get('MEMOWEAVE_NODE_EXE') or '').strip()
    if env_node.startswith('\\\\?\\') and not env_node.upper().startswith('\\\\?\\UNC\\'):
        env_node = env_node[4:]
    if env_node:
        candidates.append(Path(env_node))
    if near_dir is not None:
        candidates.append(Path(near_dir) / 'node.exe')
    found = shutil.which('node')
    if found:
        candidates.append(Path(found))
    # Official Pi Windows managed installer deploys an isolated Node 22.x under %LOCALAPPDATA%\pi-node\current\
    localappdata = (os.environ.get('LOCALAPPDATA') or '').strip()
    if localappdata:
        candidates.append(Path(localappdata) / 'pi-node' / 'current' / 'node.exe')
    userprofile = (os.environ.get('USERPROFILE') or '').strip()
    if userprofile:
        candidates.append(Path(userprofile) / 'AppData' / 'Local' / 'pi-node' / 'current' / 'node.exe')
    candidates.append(Path(r'C:\Program Files\nodejs\node.exe'))
    parents = Path(__file__).resolve().parents
    if len(parents) > 3:
        install = parents[3]
        candidates.append(install / 'pi-runtime' / 'node.exe')
        candidates.append(install / 'pi-runtime' / 'node' / 'node.exe')
    if len(parents) > 2:
        root = parents[2]
        candidates.append(root / 'pi-runtime' / 'node.exe')
        candidates.append(root / 'pi-runtime' / 'node' / 'node.exe')
        candidates.append(root / 'runtime' / 'pi' / 'node.exe')
        candidates.append(root / '.tools' / 'agent-node' / 'node.exe')
    seen = set()
    first_found = None
    for cand in candidates:
        try:
            resolved = cand.resolve(strict=True)
        except OSError:
            continue
        if not (_is_local_file(resolved) and resolved.suffix.lower() == '.exe'):
            continue
        key = str(resolved).lower()
        if key in seen:
            continue
        seen.add(key)
        if first_found is None:
            first_found = resolved
        ver = _node_version(resolved)
        if ver is not None and ver >= MIN_NODE_VERSION:
            return str(resolved)
    if first_found is not None:
        return str(first_found)
    raise ProtocolFailure('missing_node_runtime')


def _resolve_package_cli(base_dir):
    for rel in _CLI_RELS:
        direct = base_dir.joinpath(*rel)
        if direct.is_file():
            try:
                resolved = direct.resolve(strict=True)
                if _is_local_file(resolved):
                    return resolved
            except OSError:
                continue
    pkg_dir = base_dir.joinpath(*_PKG_REL)
    pkg_json = pkg_dir / 'package.json'
    if pkg_json.is_file():
        try:
            if pkg_json.stat().st_size <= 256 << 10:
                meta = json.loads(pkg_json.read_text(encoding='utf8', errors='replace'))
                bin_field = meta.get('bin') if isinstance(meta, dict) else None
                rel_entry = None
                if isinstance(bin_field, str):
                    rel_entry = bin_field.strip()
                elif isinstance(bin_field, dict):
                    val = bin_field.get('pi')
                    if isinstance(val, str):
                        rel_entry = val.strip()
                if rel_entry:
                    pkg_root = pkg_dir.resolve(strict=True)
                    target = (pkg_root / rel_entry.replace('\\', '/')).resolve(strict=True)
                    target.relative_to(pkg_root)
                    if _is_local_file(target) and target.suffix.lower() in _SCRIPT_SUFFIXES:
                        return target
        except (OSError, ValueError, json.JSONDecodeError):
            pass
    return None


def _resolve_shim_script(shim_path):
    pkg_cli = _resolve_package_cli(shim_path.parent)
    if pkg_cli is not None:
        return pkg_cli
    try:
        if shim_path.stat().st_size <= 64 << 10:
            text = shim_path.read_text(encoding='utf8', errors='replace')
            patterns = (
                # Matches %~dp0pi-launcher.js, %~dp0\node_modules\..., %dp0%\..., $basedir/...
                r'(?:%~?dp0%?|(?:\$basedir)|(?:\$PSScriptRoot))[\\/]*([^\s"\'()]+\.(?:m|c)?js)',
                # Matches PowerShell: Join-Path $basedir "pi-launcher.js" / Join-Path -Path $basedir -ChildPath "..."
                r'Join-Path\s+(?:-Path\s+)?(?:\$basedir|\$PSScriptRoot)\s+(?:-ChildPath\s+)?["\']?([^\s"\'()]+\.(?:m|c)?js)["\']?',
            )
            for pat in patterns:
                m = re.search(pat, text, re.I)
                if m:
                    rel = m[1].replace('\\', '/').lstrip('/')
                    try:
                        target = (shim_path.parent / rel).resolve(strict=True)
                    except OSError:
                        continue
                    if _is_local_file(target) and target.suffix.lower() in _SCRIPT_SUFFIXES:
                        return target
    except OSError:
        pass
    # Official Pi managed install (irm https://pi.dev/install.ps1 | iex) places pi-launcher.js next to pi.cmd/pi.ps1
    launcher = shim_path.parent / 'pi-launcher.js'
    if launcher.is_file():
        try:
            resolved = launcher.resolve(strict=True)
            if _is_local_file(resolved):
                return resolved
        except OSError:
            pass
    raise ProtocolFailure('invalid_executable')


def resolve_pi_launch(executable):
    """Return `(node_exe, cli_js)` for a Pi `.cmd`/`.ps1`/`.js` or `(pi_exe, None)`."""
    if not executable:
        raise ProtocolFailure('missing_executable')
    try:
        raw = Path(executable)
        if not raw.is_absolute() or str(raw).startswith('\\\\'):
            raise ProtocolFailure('invalid_executable')
        resolved = raw.resolve(strict=True)
    except OSError:
        raise ProtocolFailure('missing_executable') from None
    if not _is_local_file(resolved):
        raise ProtocolFailure('invalid_executable')
    suffix = resolved.suffix.lower()
    if suffix == '.exe':
        return str(resolved), None
    if suffix in _SHIM_SUFFIXES:
        script = _resolve_shim_script(resolved)
        return _find_node_executable(resolved.parent), str(script)
    if suffix in _SCRIPT_SUFFIXES:
        return _find_node_executable(resolved.parent), str(resolved)
    raise ProtocolFailure('invalid_executable')


def default_pi_executable():
    candidates = []
    for name in ('pi', 'pi.cmd', 'pi.ps1'):
        found = shutil.which(name)
        if found:
            candidates.append(Path(found))
    # Official Pi managed install: PI_CODING_AGENT_DIR/bin and %USERPROFILE%\.pi\agent\bin
    agent_dir = (os.environ.get('PI_CODING_AGENT_DIR') or '').strip()
    if agent_dir:
        bin_dir = Path(agent_dir) / 'bin'
        candidates.extend((
            bin_dir / 'pi-launcher.js',
            bin_dir / 'pi.cmd',
            bin_dir / 'pi.ps1',
        ))
    userprofile = (os.environ.get('USERPROFILE') or '').strip()
    if userprofile:
        managed_bin = Path(userprofile) / '.pi' / 'agent' / 'bin'
        candidates.extend((
            managed_bin / 'pi-launcher.js',
            managed_bin / 'pi.cmd',
            managed_bin / 'pi.ps1',
        ))
    appdata = (os.environ.get('APPDATA') or '').strip()
    if appdata:
        npm_dir = Path(appdata) / 'npm'
        candidates.append(npm_dir / 'pi.cmd')
        candidates.append(npm_dir / 'pi.ps1')
        pkg_cli = _resolve_package_cli(npm_dir)
        if pkg_cli is not None:
            candidates.append(pkg_cli)
        for rel in _CLI_RELS:
            candidates.append(npm_dir / Path(*rel))
    if userprofile:
        roaming_npm = Path(userprofile) / 'AppData' / 'Roaming' / 'npm'
        candidates.append(roaming_npm / 'pi.cmd')
        candidates.append(roaming_npm / 'pi.ps1')
        pkg_cli = _resolve_package_cli(roaming_npm)
        if pkg_cli is not None:
            candidates.append(pkg_cli)
        for rel in _CLI_RELS:
            candidates.append(roaming_npm / Path(*rel))
    seen = set()
    for cand in candidates:
        try:
            resolved = cand.resolve(strict=True)
            if not _is_local_file(resolved):
                continue
            key = str(resolved).lower()
            if key in seen:
                continue
            seen.add(key)
            suf = resolved.suffix.lower()
            if suf == '.exe' or suf in _SCRIPT_SUFFIXES:
                return str(resolved)
            if suf in _SHIM_SUFFIXES:
                return str(_resolve_shim_script(resolved))
        except (OSError, ProtocolFailure):
            continue
    return None


def _launch_args(executable):
    node_exe, cli_js = resolve_pi_launch(executable)
    return ([node_exe, cli_js] if cli_js else [node_exe]), (Path(cli_js) if cli_js else Path(node_exe))


def executable_binding(executable):
    _, target = _launch_args(executable)
    try:
        size = target.stat().st_size
    except OSError:
        raise ProtocolFailure('missing_executable') from None
    if size > 512 << 20:
        raise ProtocolFailure('invalid_executable')
    with target.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    return {'executable': str(target), 'executable_sha256': digest}


def bound_pi_executable(binding=None):
    if binding is None:
        candidate = default_pi_executable()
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
    if actual['executable_sha256'] != binding['executable_sha256']:
        raise ProtocolFailure('executable_changed')
    return actual


def _pi_env(*, offline=False):
    env = child_environment()
    env['PI_TELEMETRY'] = '0'
    if offline:
        env['PI_OFFLINE'] = '1'
    return env


def pi_version(executable):
    cmd, target = _launch_args(executable)
    env = {
        k: v for k, v in _pi_env(offline=True).items()
        if k.upper() in (
            'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'PATH', 'PATHEXT',
            'USERPROFILE', 'LOCALAPPDATA', 'APPDATA',
            'PI_CODING_AGENT_DIR', 'PI_TELEMETRY', 'PI_OFFLINE',
        )
    }
    proc = JobProcess(cmd + ['--version'], str(target.parent), env, max_processes=6, max_memory_mb=1024)
    proc.stdin.close()
    try:
        chunks = []
        err_chunks = []
        reader = threading.Thread(target=lambda: chunks.append(proc.stdout.read(8193)), daemon=True)
        err_reader = threading.Thread(target=lambda: err_chunks.append(proc.stderr.read(8193)), daemon=True)
        reader.start()
        err_reader.start()
        deadline = time.monotonic() + 20.0
        while proc.poll() is None and time.monotonic() < deadline and not (chunks and len(chunks[0]) > 8192):
            time.sleep(0.01)
        if proc.poll() is None:
            proc.kill()
        code = proc.wait(timeout=2)
        proc.terminate()
        reader.join(timeout=1)
        err_reader.join(timeout=1)
        out_raw = chunks[0] if chunks else b''
        err_raw = err_chunks[0] if err_chunks else b''
        if code or len(out_raw) > 8192 or len(err_raw) > 8192:
            raise ProtocolFailure('incompatible_version')
        # Official pi 0.74.2 writes `--version` to stderr; accept either stream.
        text = out_raw.decode('utf8', errors='replace').strip() or err_raw.decode('utf8', errors='replace').strip()
        m = re.fullmatch(r'(?:pi\s+)?v?([0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.-]+)?)', text)
        if not m or not is_supported_pi_version(m[1]):
            raise ProtocolFailure('incompatible_version')
        return m[1]
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2)
        proc.close()


_HTTP_401_RE = re.compile(
    r'(?:\b(?:http(?:/[0-9.]+)?|status|code|error|returned|response)\s*[:=]?\s*401\b|\b401\s+(?:unauthorized|unauthenticated)\b|\[401\])'
)
_PI_AUTH_NETWORK_HINTS = (
    'fetch failed', 'econnrefused', 'econnreset', 'etimedout', 'enotfound',
    'eai_again', 'enetunreach', 'ehostunreach', 'network', 'socket', 'dns', 'timeout',
)


def _is_auth_error_text(text):
    lower = str(text or '').lower()
    if any(tok in lower for tok in (
        'unauthenticated', 'not authenticated', 'not logged in', 'login required',
        'missing auth', 'missing api key', 'no api key', 'invalid api key',
        'invalid_grant', 'invalid_state', 'token expired', 'auth required',
        'sign in', 'sign-in is no longer valid', 'run /login',
        'no credentials', 'unauthorized', 'oauth refresh failed',
    )):
        return True
    return bool(_HTTP_401_RE.search(lower))


def classify_auth_error(text):
    lower = str(text or '').lower()
    if any(tok in lower for tok in (
        'invalid_grant', 'invalid_state', 'token expired', 'auth expired', 'session expired',
        'oauth expired', 'oauth refresh failed', 'sign-in is no longer valid',
        'expired', 'revoked', 'refresh_token', 'refresh failed',
    )):
        return 'expired'
    if _is_auth_error_text(lower) or 'missing_authentication' in lower:
        return 'missing'
    return 'unknown'


def pi_auth_check(executable, provider=None, model=None, timeout=12.0):
    """Read-only `pi auth check --json` probe (refreshes OAuth if needed; never passes --credentials)."""
    try:
        cmd, target = _launch_args(executable)
    except ProtocolFailure:
        return 'unknown', None
    args = cmd + ['auth', 'check', '--json']
    prov = (provider or '').strip()
    mod = (model or '').strip()
    if prov:
        args.extend(['--provider', prov])
    if mod:
        args.extend(['--model', mod])
    if not prov and not mod:
        args.extend(['--provider', 'google-ai-ultra'])
    env = _pi_env(offline=False)
    proc = JobProcess(args, str(target.parent), env, max_processes=6, max_memory_mb=1024)
    proc.stdin.close()
    try:
        out_b, err_b = [], []
        t1 = threading.Thread(target=lambda: out_b.append(proc.stdout.read(8193)), daemon=True)
        t2 = threading.Thread(target=lambda: err_b.append(proc.stderr.read(8193)), daemon=True)
        t1.start(); t2.start()
        deadline = time.monotonic() + float(timeout)
        while proc.poll() is None and time.monotonic() < deadline:
            time.sleep(0.015)
        timed_out = proc.poll() is None
        if timed_out:
            proc.kill()
        code = proc.wait(timeout=2)
        proc.terminate()
        t1.join(timeout=1); t2.join(timeout=1)
        if timed_out:
            return 'unknown', None
        out = (out_b[0] if out_b else b'').decode('utf8', errors='replace').strip()
        err = (err_b[0] if err_b else b'').decode('utf8', errors='replace').strip()
        data = None
        if out.startswith('{'):
            try:
                parsed = json.loads(out)
                if isinstance(parsed, dict):
                    data = parsed
            except ValueError:
                pass
        status = str((data or {}).get('status') or '').strip().lower()
        reason = str((data or {}).get('reason') or (data or {}).get('error') or '')
        combined = f'{status} {reason} {err}'.strip()
        low_combined = combined.lower()
        label = 'Google AI Ultra' if (prov == 'google-ai-ultra' or (data or {}).get('provider') == 'google-ai-ultra') else (prov or 'Pi CLI')
        if status == 'ready' or (code == 0 and out.lower() == 'ready'):
            return 'ready', None
        if any(tok in low_combined for tok in _PI_AUTH_NETWORK_HINTS):
            return 'unknown', None
        if status == 'invalid' or classify_auth_error(combined) == 'expired':
            return 'expired', f'{label} 授权已过期，请重新登录后点击重新检测。'
        if status == 'not_ready' or code in (1, 2):
            if str((data or {}).get('authType') or '').lower() == 'oauth':
                return 'expired', f'{label} 授权已过期，请重新登录后点击重新检测。'
            return 'missing', f'{label} 尚未完成登录授权，请登录后点击重新检测。'
        return 'unknown', None
    except (OSError, subprocess.SubprocessError):
        return 'unknown', None
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=2)
        proc.close()


def _normalize_thinking(value):
    if value is None or value == '':
        return None
    if not isinstance(value, str):
        raise ProtocolFailure('invalid_thinking_level')
    v = value.strip().lower()
    if v == 'none':
        v = 'off'
    if v not in VALID_THINKING_LEVELS:
        raise ProtocolFailure('invalid_thinking_level')
    return v


def _compact_arg_val(val, limit=140):
    if val is None or isinstance(val, (bool, dict, list)):
        return ''
    cleaned = sanitize_error_detail(str(val), limit=limit) or ''
    return cleaned


def _summarize_pi_tool(tool_id, name, args, status, cwd_label=None):
    kind = str(name or 'tool')
    mw_summary = summarize_memoweave_tool_call(kind, args, None)
    if mw_summary:
        return {'id': str(tool_id or ''), 'kind': kind, 'summary': mw_summary[:280], 'status': status}
    if isinstance(args, str):
        try:
            args = json.loads(args)
        except ValueError:
            args = {'value': args}
    summary = ''
    if isinstance(args, dict):
        if kind in ('bash', 'shell', 'exec'):
            cmd = _compact_arg_val(args.get('command') or args.get('cmd'))
            if cmd:
                summary = f'执行命令: {cmd}'
        if not summary:
            pat = ''
            for k in ('pattern', 'query', 'glob', 'regex'):
                pat = _compact_arg_val(args.get(k), 100)
                if pat:
                    break
            target = ''
            for k in ('path', 'file_path', 'filePath', 'file', 'dir', 'directory', 'cwd', 'target', 'folder', 'url'):
                target = _compact_arg_val(args.get(k), 120)
                if target:
                    break
            if pat and target:
                summary = f'{kind}: {pat} ({target})'
            elif target:
                summary = f'{kind}: {target}'
            elif pat:
                summary = f'{kind}: {pat}'
            elif kind in ('ls', 'list_dir', 'find') and cwd_label:
                summary = f'{kind}: {_compact_arg_val(cwd_label, 80)}'
    elif kind in ('ls', 'list_dir', 'find') and cwd_label:
        summary = f'{kind}: {_compact_arg_val(cwd_label, 80)}'
    if not summary:
        summary = f'调用工具: {kind}'
    return {'id': str(tool_id or ''), 'kind': kind, 'summary': summary[:240], 'status': status}


def _compact_models(raw_models):
    out = []
    for entry in raw_models:
        if not isinstance(entry, dict):
            continue
        prov = str(entry.get('provider') or '').strip()
        mid = str(entry.get('id') or '').strip()
        if not prov or not mid or prov == 'unknown' or mid == 'unknown':
            continue
        label = str(entry.get('label') or entry.get('name') or mid).strip() or mid
        out.append({'provider': prov, 'id': mid, 'label': label})
    return out


def _pi_settings_has_default_model():
    """Read-only check whether Pi's settings.json declares defaultProvider/defaultModel."""
    try:
        base = (os.environ.get('PI_CODING_AGENT_DIR') or '').strip()
        agent_dir = Path(base) if base else (Path.home() / '.pi' / 'agent')
        settings = agent_dir / 'settings.json'
        if not settings.is_file() or settings.stat().st_size > 65536:
            return False
        data = json.loads(settings.read_text(encoding='utf8'))
        if not isinstance(data, dict):
            return False
        return bool(str(data.get('defaultProvider') or '').strip() or str(data.get('defaultModel') or '').strip())
    except (OSError, ValueError):
        return False


def _pick_model(available, state_model, req_provider, req_model, *, has_settings_default=None):
    prov_req = (req_provider or '').strip() or None
    mod_req = (req_model or '').strip() or None
    if mod_req and '/' in mod_req and not prov_req:
        head, tail = mod_req.split('/', 1)
        if head and tail:
            prov_req, mod_req = head.strip(), tail.strip()
    if prov_req or mod_req:
        for item in available:
            if prov_req and item['provider'] != prov_req:
                continue
            if mod_req and item['id'] != mod_req:
                continue
            return item['provider'], item['id']
        if prov_req and mod_req:
            return prov_req, mod_req
    valid_state = None
    if isinstance(state_model, dict):
        sp = str(state_model.get('provider') or '').strip()
        sm = str(state_model.get('id') or '').strip()
        if sp and sm and sp != 'unknown' and sm != 'unknown':
            if any(m['provider'] == sp and m['id'] == sm for m in available):
                valid_state = (sp, sm)
    explicit_default = _pi_settings_has_default_model() if has_settings_default is None else bool(has_settings_default)
    if valid_state and explicit_default:
        return valid_state
    for item in available:
        if item['provider'] == 'google-ai-ultra' and item['id'] == 'gemini-4-neon':
            return item['provider'], item['id']
    for item in available:
        if item['provider'] == 'google-ai-ultra':
            return item['provider'], item['id']
    if valid_state:
        return valid_state
    return available[0]['provider'], available[0]['id']


def _extract_message_text(message):
    if not isinstance(message, dict) or message.get('role') != 'assistant':
        return ''
    content = message.get('content')
    if isinstance(content, str):
        return content
    if not isinstance(content, list):
        return ''
    parts = []
    for block in content:
        if isinstance(block, dict) and block.get('type') == 'text' and isinstance(block.get('text'), str):
            parts.append(block['text'])
    return ''.join(parts)


def _merge_usage(current, raw_usage):
    if not isinstance(raw_usage, dict):
        return current
    inp = int(raw_usage.get('input') or raw_usage.get('inputTokens') or 0)
    out = int(raw_usage.get('output') or raw_usage.get('outputTokens') or 0)
    if inp == 0 and out == 0 and not any(k in raw_usage for k in ('input', 'output', 'inputTokens', 'outputTokens')):
        return current
    prev_in = current['inputTokens'] if current else 0
    prev_out = current['outputTokens'] if current else 0
    return {'inputTokens': prev_in + inp, 'outputTokens': prev_out + out}


class PiRpcServer:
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
        thinking=None,
        on_activity=None,
        on_approval=None,
        on_delta=None,
        on_thinking=None,
        offline=False,
        retrieval_bridge=None,
    ):
        if execution_mode not in ('read_only', 'request_approval', 'full_access'):
            raise ProtocolFailure('invalid_execution_mode')
        self.live = live
        self.allow_tools = bool(allow_tools) and execution_mode != 'read_only'
        self.execution_mode = execution_mode
        self.retrieval_bridge = retrieval_bridge if isinstance(retrieval_bridge, dict) else None
        self._allowed_bridge_tool_ids = set()
        self.requested_provider = (provider or '').strip() or None
        self.requested_model = (model or '').strip() or None
        self.requested_thinking = _normalize_thinking(thinking)
        self.on_activity = on_activity
        self.on_approval = on_approval
        self.on_delta = on_delta
        self.on_thinking = on_thinking
        self.turn_sent = False
        self._turn_active = False
        self.closed = False
        self.harness_version = None
        self.protocol_sha256 = None
        self.configuration_sha256 = None
        self.session_id = None
        self.native_items = 0
        self.usage = None
        self.tool_steps = []
        self.rejected_approvals = []
        self._allowed_bridge_tool_ids.clear()
        self._sequence = 0
        self._prompt_id = None
        self._approval_wait_seconds = 0.0
        self._stderr_tail = deque(maxlen=8)
        self.cwd_label = Path(cwd).name or str(cwd) or '.'

        cmd, _ = _launch_args(executable)
        args = cmd + [
            '--mode', 'rpc', '--no-session', '--no-extensions', '--no-mcp', '--no-skills',
            '--no-prompt-templates', '--no-themes', '--no-context-files',
        ]
        env = _pi_env(offline=offline)
        if not self.allow_tools:
            if self.retrieval_bridge:
                args.extend(['--tools', 'memoweave_*'])
            else:
                args.append('--no-tools')
        elif self.execution_mode == 'request_approval':
            tools_arg = 'read,grep,find,ls,memoweave_*' if self.retrieval_bridge else 'read,grep,find,ls'
            args.extend(['--tools', tools_arg])
        env.pop('MEMOWEAVE_RETRIEVAL_URL', None)
        env.pop('MEMOWEAVE_RETRIEVAL_TOKEN', None)
        if self.retrieval_bridge:
            ext_path = Path(__file__).resolve().parent / 'pi_memoweave_ext.mjs'
            if ext_path.is_file():
                # Pi loads `pi_memoweave_ext.mjs` in-process inside the Node runtime (unlike
                # Codex/AGY/Hermes where `memoweave_mcp.py` runs as an isolated MCP subprocess),
                # so the bridge credentials are scoped exclusively to this extension launch.
                args.extend(['-e', str(ext_path)])
                env['MEMOWEAVE_RETRIEVAL_URL'] = str(self.retrieval_bridge['url'])
                env['MEMOWEAVE_RETRIEVAL_TOKEN'] = str(self.retrieval_bridge['token'])
        if self.requested_provider:
            args.extend(['--provider', self.requested_provider])
        if self.requested_model:
            args.extend(['--model', self.requested_model])
        if self.requested_thinking:
            args.extend(['--thinking', self.requested_thinking])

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
                    # Binary readline splits strictly on LF (\n), never U+2028/U+2029.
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
            data = json.dumps(payload, ensure_ascii=False).encode('utf8') + b'\n'
            self.process.stdin.write(data)
            self.process.stdin.flush()
        except (OSError, ValueError, AttributeError):
            raise ProtocolFailure('connection_closed') from None

    def _next_raw(self, deadline, timeout_code='timeout'):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            tail = ' '.join(self._stderr_tail)
            raise ProtocolFailure(timeout_code, tail or f'{timeout_code}')
        try:
            msg = self.messages.get(timeout=min(0.15, remaining))
        except queue.Empty:
            return None
        if msg.get('_closed'):
            tail = ' '.join(self._stderr_tail)
            if _is_auth_error_text(tail):
                raise ProtocolFailure('missing_authentication', tail)
            if is_rate_limit_text(tail):
                raise ProtocolFailure('rate_limited', tail)
            raise ProtocolFailure('connection_closed', tail or 'pi rpc process exited unexpectedly')
        if msg.get('_protocol_failure'):
            raise ProtocolFailure('invalid_protocol', 'malformed or oversized rpc jsonl frame')
        return msg

    def request(self, command, extra=None, timeout=25):
        self._sequence += 1
        req_id = f'req-{self._sequence}'
        payload = {'id': req_id, 'type': command}
        if extra:
            payload.update(extra)
        self.send(payload)
        deadline = time.monotonic() + timeout
        timeout_code = f'{command}_timeout'
        deferred = []
        while True:
            if not self.live():
                raise ProtocolFailure('cancelled_before_model_send')
            msg = self._next_raw(deadline, timeout_code=timeout_code)
            if msg is None:
                continue
            if msg.get('type') == 'response' and msg.get('id') == req_id:
                for item in deferred:
                    self.pending.append(item)
                if not msg.get('success'):
                    err = str(msg.get('error') or '')
                    if _is_auth_error_text(err):
                        raise ProtocolFailure('missing_authentication', err)
                    if is_rate_limit_text(err):
                        raise ProtocolFailure('rate_limited', err)
                    raise ProtocolFailure('rpc_rejected_' + command, err)
                return msg.get('data')
            deferred.append(msg)

    def initialize(self, harness_version):
        self.harness_version = harness_version
        state = self.request('get_state', timeout=25)
        if not isinstance(state, dict):
            raise ProtocolFailure('incompatible_schema')
        self.session_id = str(state.get('sessionId') or '') or None
        canonical = {
            'backend_id': BACKEND_ID,
            'harness_version': self.harness_version,
            'protocol': 'pi-rpc-jsonl-v1',
        }
        self.protocol_sha256 = hashlib.sha256(
            json.dumps(canonical, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf8')
        ).hexdigest()
        self._init_state = state
        return state

    def start_thread(self, cwd, *, mode='read_only', provider=None, model=None, thinking=None):
        if mode not in ('read_only', 'request_approval', 'full_access'):
            raise ProtocolFailure('invalid_execution_mode')
        _ = str(Path(cwd).resolve())
        state = getattr(self, '_init_state', None)
        if not isinstance(state, dict):
            state = self.request('get_state', timeout=25)
        avail_data = self.request('get_available_models', timeout=25)
        raw_models = avail_data.get('models') if isinstance(avail_data, dict) else None
        if not isinstance(raw_models, list):
            raise ProtocolFailure('incompatible_schema')
        all_models = _compact_models(raw_models)
        if not all_models:
            raise ProtocolFailure('missing_authentication')
        eff_provider_req = (provider or '').strip() or self.requested_provider
        eff_model_req = (model or '').strip() or self.requested_model
        eff_thinking_req = _normalize_thinking(thinking) if thinking not in (None, '') else self.requested_thinking

        chosen_provider, chosen_model = _pick_model(
            all_models, state.get('model'), eff_provider_req, eff_model_req,
        )
        cur = state.get('model') if isinstance(state.get('model'), dict) else {}
        if cur.get('provider') != chosen_provider or cur.get('id') != chosen_model:
            switched = self.request(
                'set_model', {'provider': chosen_provider, 'modelId': chosen_model}, timeout=25,
            )
            if isinstance(switched, dict) and switched.get('provider') and switched.get('id'):
                chosen_provider = str(switched['provider']).strip()
                chosen_model = str(switched['id']).strip()

        cur_thinking = str(state.get('thinkingLevel') or 'off').strip().lower()
        chosen_thinking = eff_thinking_req or (cur_thinking if cur_thinking in VALID_THINKING_LEVELS else 'off')
        if eff_thinking_req and eff_thinking_req != cur_thinking:
            self.request('set_thinking_level', {'level': eff_thinking_req}, timeout=25)

        routing_env = {
            k: v for k, v in child_environment().items()
            if k.upper() in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY', 'PI_CODING_AGENT_DIR')
        }
        self.configuration_sha256 = hashlib.sha256(
            json.dumps(
                {
                    'provider': chosen_provider,
                    'model': chosen_model,
                    'thinking': chosen_thinking,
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
            'thinking': chosen_thinking,
            'available_models': all_models[:64],
            'data_route': {'kind': 'external', 'provider_id': chosen_provider},
            'capabilities': {
                'structured_drafts': True,
                'ephemeral_threads': True,
                'interruption': True,
                'native_tools': self.allow_tools,
                'original_file_edits': self.allow_tools and self.execution_mode == 'full_access',
                'external_delivery': False,
                'provider_hard_output_token_limit': False,
            },
        }

    def rebind_callbacks(self, *, live=None, on_activity=None, on_approval=None, on_delta=None, on_thinking=None):
        if live is not None:
            self.live = live
        self.on_activity = on_activity
        self.on_approval = on_approval
        self.on_delta = on_delta
        self.on_thinking = on_thinking

    def reset_ephemeral_session(self, timeout=10.0):
        if self.closed or self.process is None or self.process.poll() is not None or self._turn_active:
            raise ProtocolFailure('warm_session_unavailable')
        self.turn_sent = False
        self._turn_active = False
        self.native_items = 0
        self.usage = None
        self.tool_steps = []
        self.rejected_approvals = []
        self._allowed_bridge_tool_ids.clear()
        self._prompt_id = None
        self._approval_wait_seconds = 0.0
        self.pending.clear()
        data = self.request('new_session', timeout=timeout)
        if isinstance(data, dict) and data.get('cancelled'):
            raise ProtocolFailure('new_session_cancelled')
        return data

    def start_turn(self, text, schema=None):
        self._sequence += 1
        self._prompt_id = f'req-{self._sequence}'
        self.turn_sent = True
        self._turn_active = True
        self.send({'id': self._prompt_id, 'type': 'prompt', 'message': text})

    def _handle_extension_ui(self, msg):
        method = str(msg.get('method') or '')
        req_id = msg.get('id')
        if method not in ('select', 'confirm', 'input', 'editor'):
            return
        if not req_id:
            return
        if not self.allow_tools:
            self.send({'type': 'extension_ui_response', 'id': req_id, 'cancelled': True})
            raise ProtocolFailure('unexpected_server_request')
        if method in ('confirm', 'select') and self.on_approval:
            title = str(msg.get('title') or '请求确认')[:240]
            details = str(msg.get('message') or '')[:2000]
            started = time.monotonic()
            approved = bool(self.on_approval(str(req_id), f'extension_ui/{method}', title, details))
            self._approval_wait_seconds += max(0.0, time.monotonic() - started)
            if not self.live():
                self.send({'type': 'extension_ui_response', 'id': req_id, 'cancelled': True})
                return
            if method == 'confirm':
                self.send({'type': 'extension_ui_response', 'id': req_id, 'confirmed': approved})
                return
            opts = msg.get('options') if isinstance(msg.get('options'), list) else []
            if approved and opts:
                self.send({'type': 'extension_ui_response', 'id': req_id, 'value': str(opts[0])})
                return
        self.send({'type': 'extension_ui_response', 'id': req_id, 'cancelled': True})

    def _cancel_active_turn(self):
        if self._turn_active:
            try:
                self.send({'type': 'abort'})
            except ProtocolFailure:
                self._turn_active = False
                return 'interrupted'
        deadline = time.monotonic() + 6.0
        while time.monotonic() < deadline and self._turn_active:
            try:
                msg = self.pending.popleft() if self.pending else self._next_raw(deadline)
            except ProtocolFailure:
                break
            if msg is None:
                continue
            if msg.get('type') == 'agent_end':
                self._turn_active = False
                return 'interrupted'
            if msg.get('type') == 'extension_ui_request' and msg.get('id'):
                try:
                    self.send({'type': 'extension_ui_response', 'id': msg['id'], 'cancelled': True})
                except ProtocolFailure:
                    break
        self._turn_active = False
        return 'interrupted'

    def _upsert_tool_step(self, step):
        existing = next((s for s in self.tool_steps if step['id'] and s['id'] == step['id']), None)
        if existing:
            existing.update(step)
            step = dict(existing)
        else:
            self.tool_steps.append(step)
        if self.on_activity:
            self.on_activity(dict(step))

    def wait_turn(self, timeout=300, expect_json=True):
        deadline = time.monotonic() + timeout
        chunks = []
        last_assistant_text = ''
        last_stop_reason = None
        last_error = ''
        saw_usage = False
        while True:
            if not self.live():
                status = self._cancel_active_turn()
                raise ProtocolFailure('cancelled_ack_' + status)
            msg = self.pending.popleft() if self.pending else self._next_raw(deadline, timeout_code='turn_timeout')
            if msg is None:
                continue
            if self._approval_wait_seconds > 0:
                deadline += self._approval_wait_seconds
                self._approval_wait_seconds = 0.0
            mtype = msg.get('type')
            if mtype == 'response' and msg.get('id') == self._prompt_id:
                if not msg.get('success'):
                    self._turn_active = False
                    err = msg.get('error') or ''
                    if _is_auth_error_text(err):
                        raise ProtocolFailure('missing_authentication', err)
                    if is_rate_limit_text(err):
                        raise ProtocolFailure('rate_limited', err)
                    raise ProtocolFailure('turn_failed', err)
                continue
            if mtype == 'extension_ui_request':
                self._handle_extension_ui(msg)
                continue
            if mtype == 'message_update':
                ev = msg.get('assistantMessageEvent') or {}
                etype = ev.get('type')
                if etype == 'text_delta':
                    delta = ev.get('delta')
                    if isinstance(delta, str) and delta:
                        chunks.append(delta)
                        if not expect_json and self.on_delta:
                            self.on_delta(delta)
                elif etype == 'thinking_delta':
                    delta = ev.get('delta')
                    if isinstance(delta, str) and delta and self.on_thinking:
                        self.on_thinking(delta)
                elif etype in ('thinking_start', 'thinking_end'):
                    pass
                elif etype == 'error':
                    reason = str(ev.get('reason') or '')
                    if reason == 'aborted':
                        last_stop_reason = 'aborted'
                    else:
                        last_stop_reason = 'error'
                        raw_err = ev.get('error') or ev.get('errorMessage') or ev.get('message') or ''
                        last_error = sanitize_error_detail(raw_err, 320) or str(raw_err)
                continue
            if mtype == 'tool_execution_start':
                tool_name = str(msg.get('toolName') or '')
                tool_id = str(msg.get('toolCallId') or '')
                if not self.allow_tools:
                    if not (getattr(self, 'retrieval_bridge', None) and _is_memoweave_acp_name(tool_name)):
                        self.native_items += 1
                        self._cancel_active_turn()
                        raise ProtocolFailure('unexpected_native_item')
                    if tool_id:
                        self._allowed_bridge_tool_ids.add(tool_id)
                self.native_items += 1
                step = _summarize_pi_tool(
                    msg.get('toolCallId'), msg.get('toolName'), msg.get('args'), 'running', self.cwd_label,
                )
                self._upsert_tool_step(step)
                continue
            if mtype == 'tool_execution_end':
                tool_name = str(msg.get('toolName') or '')
                tool_id = str(msg.get('toolCallId') or '')
                if not self.allow_tools:
                    allowed_ids = getattr(self, '_allowed_bridge_tool_ids', ())
                    if not (
                        getattr(self, 'retrieval_bridge', None)
                        and (_is_memoweave_acp_name(tool_name) or (not tool_name and tool_id and tool_id in allowed_ids))
                    ):
                        self.native_items += 1
                        self._cancel_active_turn()
                        raise ProtocolFailure('unexpected_native_item')
                status = 'failed' if msg.get('isError') else 'completed'
                res_obj = msg.get('result')
                res_brief = summarize_memoweave_tool_output(res_obj)
                if not res_brief and isinstance(res_obj, dict):
                    content = res_obj.get('content')
                    if isinstance(content, list):
                        joined = '\n'.join(str(c.get('text') or '') for c in content if isinstance(c, dict)).strip()
                        if joined.startswith('{'):
                            try:
                                parsed = json.loads(joined)
                                for lk, unit in (('hits', '条记忆'), ('results', '条结果'), ('nodes', '个图谱节点'), ('entries', '条时间线'), ('sources', '份来源')):
                                    arr = parsed.get(lk)
                                    if isinstance(arr, list):
                                        res_brief = f'命中 {len(arr)} {unit}'
                                        break
                            except Exception:
                                pass
                existing = next((s for s in self.tool_steps if msg.get('toolCallId') and s['id'] == str(msg['toolCallId'])), None)
                if existing:
                    existing['status'] = status
                    if res_brief and ' → ' not in str(existing.get('summary') or ''):
                        existing['summary'] = f'{existing.get("summary", "")} → {res_brief}'[:280]
                    if self.on_activity:
                        self.on_activity(dict(existing))
                else:
                    self._upsert_tool_step(_summarize_pi_tool(msg.get('toolCallId'), msg.get('toolName'), None, status, self.cwd_label))
                continue
            if mtype == 'message_end':
                message = msg.get('message')
                if isinstance(message, dict) and message.get('role') == 'assistant':
                    txt = _extract_message_text(message)
                    if txt:
                        last_assistant_text = txt
                    merged = _merge_usage(self.usage, message.get('usage'))
                    if merged is not self.usage:
                        self.usage = merged
                        saw_usage = True
                    if message.get('stopReason'):
                        last_stop_reason = str(message['stopReason'])
                    if message.get('errorMessage'):
                        last_error = str(message['errorMessage'])
                continue
            if mtype == 'agent_end':
                self._turn_active = False
                messages = msg.get('messages') if isinstance(msg.get('messages'), list) else []
                for entry in messages:
                    if isinstance(entry, dict) and entry.get('role') == 'assistant':
                        txt = _extract_message_text(entry)
                        if txt:
                            last_assistant_text = txt
                        if not saw_usage:
                            self.usage = _merge_usage(self.usage, entry.get('usage'))
                        if entry.get('stopReason'):
                            last_stop_reason = str(entry['stopReason'])
                        if entry.get('errorMessage'):
                            last_error = str(entry['errorMessage'])
                if last_stop_reason == 'aborted' or not self.live():
                    raise ProtocolFailure('cancelled_ack_interrupted')
                if last_stop_reason == 'error' or last_error:
                    detail = last_error or ' '.join(self._stderr_tail) or 'agent ended with error'
                    if _is_auth_error_text(detail):
                        raise ProtocolFailure('missing_authentication', detail)
                    if is_rate_limit_text(detail):
                        raise ProtocolFailure('rate_limited', detail)
                    raise ProtocolFailure('turn_failed', detail)
                streamed = ''.join(chunks)
                final_text = streamed if streamed.strip() else last_assistant_text
                if not expect_json:
                    if len(final_text.encode('utf8')) > (512 << 10):
                        raise ProtocolFailure('invalid_final_size')
                    return final_text.strip() if final_text.strip() else '操作已完成。'
                candidate = last_assistant_text if last_assistant_text.strip() else streamed
                if len(candidate.encode('utf8')) > (256 << 10):
                    raise ProtocolFailure('invalid_final_size')
                try:
                    return _extract_json_object(candidate)
                except ProtocolFailure:
                    if streamed and streamed != candidate:
                        return _extract_json_object(streamed)
                    raise

    def close(self):
        if self.closed:
            return
        self.closed = True
        if self.process is None:
            return
        if self._turn_active and self.process.poll() is None:
            try:
                self.send({'type': 'abort'})
                end = time.monotonic() + 1.5
                while time.monotonic() < end:
                    msg = self._next_raw(end)
                    if msg is None:
                        continue
                    if msg.get('type') == 'agent_end' or (msg.get('type') == 'response' and msg.get('command') == 'abort'):
                        break
            except (ProtocolFailure, OSError, ValueError):
                pass
            self._turn_active = False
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


def open_pi_rpc(
    executable,
    cwd,
    *,
    live=lambda: True,
    allow_tools=False,
    execution_mode='read_only',
    provider=None,
    model=None,
    thinking=None,
    on_activity=None,
    on_approval=None,
    on_delta=None,
    on_thinking=None,
    offline=False,
    version=None,
    retrieval_bridge=None,
):
    version = version if version is not None else pi_version(executable)
    server = PiRpcServer(
        executable,
        cwd,
        live=live,
        allow_tools=allow_tools,
        execution_mode=execution_mode,
        provider=provider,
        model=model,
        thinking=thinking,
        on_activity=on_activity,
        on_approval=on_approval,
        on_delta=on_delta,
        on_thinking=on_thinking,
        offline=offline,
        retrieval_bridge=retrieval_bridge,
    )
    try:
        server.initialize(version)
        return server
    except BaseException:
        server.close()
        raise
