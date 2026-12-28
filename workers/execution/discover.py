"""Read installed Agent metadata without turns, installing packages or reading auth files."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from codex_appserver import executable_metadata, open_appserver, ProtocolFailure, is_supported_version
from agy_acp import default_agy_executable, is_supported_agy_version, open_agy_acp
from pi_rpc import (classify_auth_error as pi_classify_auth_error, default_pi_executable,
                    executable_binding as pi_executable_binding, is_supported_pi_version,
                    open_pi_rpc, pi_auth_check, pi_version)
from hermes_cli import (classify_auth_error as hermes_classify_auth_error, default_hermes_executable,
                        hermes_version, is_supported_hermes_version, open_hermes)
from process_job import JobProcess

AGENTS = [('codex', 'Codex'), ('agy', 'Antigravity CLI'), ('pi', 'Pi CLI'), ('hermes', 'Hermes Agent'), ('claude', 'Claude Code'), ('dsh', 'DeepSeek Harness'), ('opencode', 'OpenCode')]
REAUTH_COMMANDS = {
    'pi': 'pi auth login google-ai-ultra',
    'hermes': 'hermes login',
    'codex': 'codex login',
    'agy': 'agy login',
}


def reauth_command_for(agent):
    return REAUTH_COMMANDS.get(agent)


def normal_executable(path, allowed_suffixes=('.exe',)):
    path = Path(path)
    if not path.is_absolute() or str(path).startswith('\\\\'):
        raise ValueError('non_local_executable')
    resolved = path.resolve(strict=True)
    if not resolved.is_file() or resolved.suffix.lower() not in allowed_suffixes:
        raise ValueError('native_executable_required')
    return resolved


def version_of(executable):
    # No prompt, key, tool configuration or work body is passed to a version probe.
    environment = {key: value for key, value in os.environ.items() if key.upper() in
                   ('SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'PATH', 'PATHEXT', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA')}
    process = JobProcess([str(executable), '--version'], str(executable.parent), environment)
    process.stdin.close()
    try:
        # Bound both time and buffered stdout. A noisy or hung CLI remains unknown.
        import threading
        result = []
        reader = threading.Thread(target=lambda: result.append(process.stdout.read(8193)), daemon=True)
        reader.start()
        deadline = time.monotonic() + 3
        while process.poll() is None and time.monotonic() < deadline and not (result and len(result[0]) > 8192):
            time.sleep(.01)
        if process.poll() is None:
            process.kill()
        code = process.wait(timeout=2)
        process.terminate()  # also collect descendants of a CLI that exited early
        reader.join(timeout=1)
        if code or not result or len(result[0]) > 8192:
            return None
        text = result[0].decode('utf8', errors='replace').strip()
        match = re.fullmatch(r'(?:codex-cli |agy\s+|v|Claude Code )?v?([0-9]+\.[0-9]+\.[0-9]+)(?: \(Claude Code\))?', text)
        return match[1] if match else None
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=2)
        process.close()


def _wire_models(raw):
    if not isinstance(raw, list):
        return []
    out = []
    for item in raw[:64]:
        if not isinstance(item, dict):
            continue
        prov = str(item.get('provider') or '').strip()
        mid = str(item.get('id') or '').strip()
        if not prov or not mid or prov == 'unknown' or mid == 'unknown':
            continue
        lbl = str(item.get('label') or item.get('name') or mid).strip() or mid
        out.append({'provider': prov[:256], 'id': mid[:256], 'label': lbl[:256]})
    return out


def digest(executable):
    if executable.stat().st_size > 512 << 20:
        raise ValueError('executable_too_large')
    with executable.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def inspect(agent, label, candidate):
    result = dict(id=agent, label=label, installed=bool(candidate), executable=None,
                  executable_sha256=None, version=None, configuration='unknown',
                  protocol='unverified', readonly_query=False, execution_modes=[], code='not_installed')
    if not candidate:
        return result
    try:
        allowed = ('.exe', '.cmd', '.ps1', '.js', '.mjs', '.cjs') if agent == 'pi' else ('.exe',)
        executable = normal_executable(candidate, allowed_suffixes=allowed)
        if agent == 'pi':
            binding = pi_executable_binding(executable)
            executable = Path(binding['executable'])
            result.update(executable=binding['executable'], executable_sha256=binding['executable_sha256'],
                          version=pi_version(executable), code='adapter_not_verified')
        elif agent == 'hermes':
            result.update(executable=str(executable), executable_sha256=digest(executable),
                          version=hermes_version(executable), code='adapter_not_verified')
        else:
            result.update(executable=str(executable), executable_sha256=digest(executable),
                          version=version_of(executable), code='adapter_not_verified')
        if agent not in ('codex', 'agy', 'pi', 'hermes'):
            return result
        reauth_cmd = reauth_command_for(agent)
        if reauth_cmd:
            result['reauth_command'] = reauth_cmd
        if agent == 'agy':
            if not is_supported_agy_version(result['version']):
                result['code'] = 'incompatible_version'
                return result
            last_error = None
            for attempt in range(2):
                if attempt > 0:
                    time.sleep(0.35)
                server = None
                with tempfile.TemporaryDirectory(prefix='MemoWeave-agy-metadata-', ignore_cleanup_errors=True) as folder:
                    try:
                        server = open_agy_acp(executable, folder)
                        backend = server.start_thread(folder, mode='read_only')
                        result.update(configuration='configured', protocol='verified_readonly', readonly_query=True,
                                      code='readonly_only', provider=backend['model_provider'], model=backend['model'],
                                      protocol_sha256=backend['protocol_sha256'], auth_status='ready')
                        result['configuration_sha256'] = server.configuration_sha256
                        last_error = None
                        break
                    except ProtocolFailure as err:
                        last_error = err
                    finally:
                        if server:
                            server.close()
            if last_error is not None:
                raise last_error
        elif agent == 'pi':
            if not is_supported_pi_version(result['version']):
                result['code'] = 'incompatible_version'
                return result
            server = None
            with tempfile.TemporaryDirectory(prefix='MemoWeave-pi-metadata-', ignore_cleanup_errors=True) as folder:
                try:
                    server = open_pi_rpc(executable, folder, offline=True, version=result['version'])
                    backend = server.start_thread(folder, mode='read_only')
                    result.update(configuration='configured', protocol='verified_readonly', readonly_query=True,
                                  code='readonly_only', provider=backend['model_provider'], model=backend['model'],
                                  protocol_sha256=backend['protocol_sha256'])
                    result['configuration_sha256'] = server.configuration_sha256
                    models = _wire_models(backend.get('available_models'))
                    if models:
                        result['available_models'] = models
                    a_status, a_hint = pi_auth_check(executable, provider=backend['model_provider'], model=backend['model'])
                    result['auth_status'] = a_status if a_status in ('ready', 'expired', 'missing') else 'ready'
                    if a_hint:
                        result['auth_hint'] = a_hint
                finally:
                    if server:
                        server.close()
        elif agent == 'hermes':
            if not is_supported_hermes_version(result['version']):
                result['code'] = 'incompatible_version'
                return result
            server = None
            with tempfile.TemporaryDirectory(prefix='MemoWeave-hermes-metadata-', ignore_cleanup_errors=True) as folder:
                try:
                    server = open_hermes(executable, folder, version=result['version'])
                    backend = server.start_thread(folder, mode='read_only')
                    result.update(configuration='configured', protocol='verified_readonly', readonly_query=True,
                                  code='readonly_only', provider=backend['model_provider'], model=backend['model'],
                                  protocol_sha256=backend['protocol_sha256'])
                    result['configuration_sha256'] = server.configuration_sha256
                    models = _wire_models(backend.get('available_models'))
                    if models:
                        result['available_models'] = models
                    result['auth_status'] = server.auth_status if server.auth_status in ('ready', 'expired', 'missing') else 'ready'
                    if server.auth_hint:
                        result['auth_hint'] = server.auth_hint
                finally:
                    if server:
                        server.close()
        else:
            if not is_supported_version(result['version']):
                result['code'] = 'incompatible_version'
                return result
            metadata = executable_metadata(executable)
            result['version'] = metadata['harness_version']
            server = None
            with tempfile.TemporaryDirectory(prefix='MemoWeave-agent-metadata-', ignore_cleanup_errors=True) as folder:
                try:
                    server = open_appserver(executable, folder)
                    backend = server.start_thread(folder)
                    result.update(configuration='configured', protocol='verified_readonly', readonly_query=True,
                                  code='readonly_only', provider=backend['model_provider'], model=backend['model'],
                                  protocol_sha256=metadata['protocol_sha256'], auth_status='ready')
                    result['configuration_sha256'] = server.configuration_sha256
                finally:
                    if server:
                        server.close()
        # This adapter exposes no Core tool callback; all three execution modes
        # stay unavailable rather than translating labels into prompt text.
        if digest(executable) != result['executable_sha256']:
            result.update(configuration='unknown', protocol='unverified', readonly_query=False, code='executable_changed')
    except ProtocolFailure as error:
        result['code'] = error.code if error.code in ('missing_authentication', 'incompatible_version', 'incompatible_schema') else 'metadata_probe_failed'
        if error.code == 'missing_authentication':
            result['configuration'] = 'missing_authentication'
            det = getattr(error, 'detail', None) or ''
            cls = hermes_classify_auth_error(det) if agent == 'hermes' else pi_classify_auth_error(det)
            hint = None
            if agent == 'pi' and cls != 'expired' and result.get('executable'):
                chk_status, chk_hint = pi_auth_check(result['executable'])
                if chk_status in ('expired', 'missing'):
                    cls, hint = chk_status, chk_hint
            auth_status = 'expired' if cls == 'expired' else 'missing'
            result['auth_status'] = auth_status
            if not hint:
                if auth_status == 'expired':
                    subj = 'Google AI Ultra' if agent == 'pi' else label
                    hint = f'{subj} 授权已过期，请重新登录后点击重新检测。'
                else:
                    hint = f'{label} 尚未完成登录授权，请登录后点击重新检测。'
            result['auth_hint'] = hint
    except (OSError, ValueError, subprocess.SubprocessError):
        result['code'] = 'native_probe_unavailable'
    return result


def candidate_for(agent):
    if agent == 'agy':
        return default_agy_executable()
    if agent == 'pi':
        return default_pi_executable()
    if agent == 'hermes':
        return default_hermes_executable()
    candidate = shutil.which(agent)
    if candidate or agent != 'codex':
        return candidate
    local_app_data = os.environ.get('LOCALAPPDATA')
    if local_app_data:
        installed = Path(local_app_data) / 'Programs/OpenAI/Codex/bin/codex.exe'
        if installed.is_absolute() and installed.is_file():
            return str(installed)
    return None


def main():
    started = time.monotonic()
    with ThreadPoolExecutor(max_workers=len(AGENTS)) as pool:
        futs = [pool.submit(inspect, agent, label, candidate_for(agent)) for agent, label in AGENTS]
        agents = [fut.result() for fut in futs]
    print(json.dumps(dict(schema_version=1, agents=agents, model_send=False,
                          elapsed_ms=int((time.monotonic()-started)*1000)), separators=(',', ':')), flush=True)


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf8')
    main()
