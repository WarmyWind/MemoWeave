"""Freeze UIW-011 actual permission/reading evidence without hiding failed runs."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import socket
import subprocess
import uuid
import psutil

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/desktop'
FINAL = ROOT / 'evals/modules/UIW/evidence/execution-permissions'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main():
    assert not FINAL.exists(), 'Never overwrite frozen evidence'
    names = ['execution-permissions', 'execution-permissions-classified-preflight',
             'execution-permissions-resume-postwrite', 'execution-permissions-resume-race',
             'execution-reading', 'execution-reading-scoped-server',
             'execution-reading-native', 'execution-approval-layout', 'preflight-error']
    matrix = read(BASE / 'execution-permissions-resume-race/native.json')
    modes = read(BASE / 'execution-permissions-resume-postwrite/native.json')
    failed = read(BASE / 'execution-permissions-classified-preflight/native.json')
    reading = read(BASE / 'execution-reading-native/native.json')
    layout = read(BASE / 'execution-approval-layout/native.json')
    browser = read(BASE / 'execution-reading-scoped-server/browser.json')
    diagnostic = read(BASE / 'preflight-error/controlled-http401.json')
    assert matrix['complete'] and matrix['actor_closed'] and len(matrix['checks']) == 6
    assert reading['complete'] and reading['actor_closed'] and len(reading['checks']) == 3
    assert layout['complete'] and layout['actor_closed'] and len(layout['checks']) == 3
    assert browser['complete'] and len(browser['checks']) == 7
    assert diagnostic['failure_detail'] == {'code': 'http_error', 'http_status': 401}
    assert not diagnostic['private_error_body_released'] and not diagnostic['external_credentials_used']
    assert matrix['race']['parameter_substitution_rejected'] and matrix['race']['stale_approval_rejected']
    assert matrix['race']['stale_mode_revision_rejected'] and matrix['race']['after']['turns'][-1]['state'] == 'cancelled'
    assert all(c['no_file_created'] and c['turn']['state'] == 'cancelled' for c in matrix['cases'])
    assert matrix['final_default'] == 'request_approval' and matrix['query_only_backend']['execution_modes'] == []
    assert matrix['query_only_backend']['actual_discovery'] and layout['stale_valid_ticket_rejected']
    assert reading['actual_answer']['turn']['tool_calls'] == 0 and reading['minimum_viewport']['keyboard_send_reachable']
    binary = sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert all(v['binary_sha256'] == binary for v in [matrix, modes, failed, reading, layout])
    assert binary == 'd86945c251fd974e1bdf278019ef1e10a4e82047609b4dbb796ae29268b4576c'
    source_failed = failed['failure_snapshot']
    assert source_failed['turns'][-1]['failure_detail'] == {'code': 'network', 'http_status': None}
    assert not matrix['recovered_request_case']['whole_turn_succeeded']
    assert matrix['recovered_request_case']['sha256'] == sha(BASE / 'execution-permissions-classified-preflight/native.json')
    assert matrix['prior_mode_cases']['sha256'] == sha(BASE / 'execution-permissions-resume-postwrite/native.json')
    assert modes['error'] == "ReferenceError: Cannot access 'pending' before initialization"
    assert [c['mode'] for c in modes['cases']] == ['auto_approve', 'full_access']
    assert all(c['turn']['state'] == 'completed' for c in modes['cases'])

    folders = {str((ROOT / v['profile']).resolve()).lower() for v in [matrix, modes, failed, reading, layout]}
    live = []
    workers = []
    actors = []
    unavailable = 0
    actor_names = {'execution-permissions-native.cjs', 'execution-reading-native.cjs', 'execution-approval-layout-native.cjs', 'execution-reading-browser.cjs'}
    for proc in psutil.process_iter(['pid', 'name', 'exe', 'cmdline']):
        try:
            exe = (proc.info['exe'] or '').lower()
            argv = proc.info['cmdline'] or []
            command = ' '.join(argv).lower()
            if not exe or not argv:
                unavailable += 1
            if any(exe.startswith(folder + '\\') or folder + '\\webview' in command for folder in folders):
                live.append({'pid': proc.pid, 'created_seconds': proc.create_time(), 'name': proc.info['name']})
            if (proc.info['name'] or '').lower() == 'node.exe':
                if any(a.replace('\\', '/').endswith('workers/agent/host.mjs') for a in argv):
                    workers.append(proc.pid)
                if any(Path(a).name in actor_names for a in argv[1:3]):
                    actors.append(proc.pid)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            unavailable += 1
    ports = []
    for port in [19349, 19350, 19351, 1437]:
        with socket.socket() as client:
            client.settimeout(.2)
            if client.connect_ex(('127.0.0.1', port)) == 0:
                ports.append(port)
    assert not live and not workers and not actors and not ports, (live, workers, actors, ports)
    stage = ROOT / '.local' / ('execution-permissions-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    for name in names:
        shutil.copytree(BASE / name, stage / name)
    files = stage / 'verified-mode-files'
    files.mkdir()
    originals = [(source_failed, 'request_approval')]
    originals += [({'turns': [c['turn']], 'artifacts': [c['artifact']]}, c['mode']) for c in modes['cases']]
    for session, mode in originals:
        writes = [step for step in session['turns'][-1]['steps'] if step['tool'] == 'write_markdown']
        assert len(writes) == 1 and writes[0]['state'] == 'completed'
        artifact = session['artifacts'][0]
        path = ROOT / failed['profile'] / 'profile/exports' / artifact['name']
        assert sha(path) == artifact['sha256']
        assert path.read_text(encoding='utf8') == 'Explicit ' + mode + ' native software validation.'
        shutil.copyfile(path, files / (mode + '.md'))

    def log(name):
        raw = (ROOT / '.local' / name).read_bytes()
        body = raw.decode('utf16' if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else 'utf-8-sig', errors='replace')
        (stage / name).write_text('\n'.join(line for line in body.splitlines() if len(line) < 2000
            and not any(t in line for t in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return body

    totals = []
    for name in ['1117-uiw-permissions-agent-tests.log', '1117-uiw-permissions-root-tests.log', '1117-uiw-permissions-consumers.log']:
        totals += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(name))
    assert sum(int(n) for n, _ in totals) == 66 and sum(int(n) for _, n in totals) == 33
    assert '1 passed; 0 failed' in log('1117-uiw-preflight-http401.log')
    assert 'Finished `dev` profile' in log('1117-uiw-permissions-clippy.log')
    assert 'Finished `dev` profile' in log('1117-uiw-permissions-final-build.log')
    assert not log('1117-uiw-permissions-final-types.log').strip()
    assert 'built in' in log('1117-uiw-permissions-final-vite.log')
    for name in ['1117-uiw-permissions-native.log', '1117-uiw-permissions-classified-native.log',
                 '1117-uiw-permissions-resume.log', '1117-uiw-permissions-resume-race.log',
                 '1117-uiw-execution-reading-browser.log', '1117-uiw-execution-reading-browser-scoped.log',
                 '1117-uiw-execution-reading-native.log', '1117-uiw-execution-approval-layout.log',
                 '1117-uiw-permissions-boundaries.log', '1117-uiw-permissions-schemas.log', '1117-uiw-permissions-plan.log']:
        log(name)
    # All newly installed packages have their actual local license text retained.
    git = str(ROOT / '.tools/mingit/cmd/git.exe')
    before = json.loads(subprocess.check_output([git, 'show', 'c3a0f48:apps/windows/package-lock.json'], cwd=ROOT))['packages']
    packages = read(ROOT / 'apps/windows/package-lock.json')['packages']
    licenses = []
    for name in sorted(set(packages) - set(before)):
        directory = ROOT / 'apps/windows' / name
        texts = [p for p in directory.iterdir() if p.is_file() and p.name.lower().startswith(('license', 'licence', 'copying', 'notice'))]
        assert texts
        licenses.append({'package': name, 'version': packages[name]['version'], 'license': packages[name].get('license'),
            'integrity': packages[name].get('integrity'), 'actual_license_files': [
                {'name': p.name, 'sha256': sha(p), 'text': p.read_text(encoding='utf8')} for p in texts]})
    assert len(licenses) == 99
    write(stage / 'new-dependency-licenses.json', licenses)
    reviewed = ['execution-permissions-resume-race/query-only-modes-disabled.png',
                'execution-reading-native/actual-model-formatted.png', 'execution-reading-native/actual-minimum-reading.png',
                'execution-approval-layout/pending-approval-minimum.png', 'execution-approval-layout/pending-cancelled-mode-change.png',
                'execution-reading-scoped-server/formatted-identifiers-folded.png']
    write(stage / 'manual-review.json', {'recorded_at': datetime.now().astimezone().isoformat(),
        'actually_viewed': {name: sha(BASE / name) for name in reviewed},
        'actual_Sol_answer_read_in_full': True,
        'limits': 'Earlier mode screenshots were captured before the React terminal poll settled; they are retained, not called final terminal-state screenshots. The new approval viewport and reading screenshots were checked against actual Core/DOM states. The scrollable approval panel need not show its full title, long filename, preview and buttons simultaneously.'})
    sources = ['apps/windows/package.json', 'apps/windows/package-lock.json', 'apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinAnswer.tsx', 'apps/windows/src/features/chat/ExecutionPermissions.tsx',
        'apps/windows/src/features/chat/ChatPane.tsx', 'apps/windows/src/features/chat/chat.css',
        'crates/agent-host/src/pi_process.rs', 'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/pi_intent.rs',
        'crates/app-runtime/src/imported_memory.rs', 'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_preflight_error_tests.rs',
        'evals/modules/UIW/native-session-harness.cjs', 'evals/modules/UIW/execution-permissions-native.cjs',
        'evals/modules/UIW/execution-reading-native.cjs', 'evals/modules/UIW/execution-approval-layout-native.cjs',
        'evals/modules/UIW/execution-reading-browser.cjs', 'evals/modules/UIW/fixtures/execution-reading.html',
        'evals/modules/UIW/fixtures/execution-reading.tsx', 'specs/desktop-ui/execution-permissions.md', 'tools/build/record-execution-permissions.py']
    write(stage / 'source-sha256.json', {name: sha(ROOT / name) for name in sources})
    write(stage / 'process-census.json', {'matching_live_owned_app_or_WebView_processes': live, 'live_Pi_host_workers': workers,
        'live_test_actor_nodes': actors, 'listening_test_ports': ports, 'unreadable_process_metadata_count': unavailable,
        'scope': 'Executable/command-line census and test-port checks after all actors closed their own process trees; unreadable metadata is not Windows kernel-handle proof.',
        'unrelated_processes_stopped': False})
    write(stage / 'metrics.json', {'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'UIW-011',
        'accepted_cards': ['UIW-011'], 'card_status': 'done', 'binary_sha256': binary, 'model': 'gpt-6.1-sol',
        'provider': 'pi-ai/openai-codex', 'ordinary_unique_Rust_passed': 66, 'default_ignored_Rust': 33,
        'explicit_Root_HTTP401_diagnostic_passed': 1, 'ignored_not_run_in_this_increment': 32,
        'V1_independently_verified_mode_files': 3, 'V2_real_parameter_and_mode_races': True,
        'V3_real_query_only_backend_disabled': matrix['query_only_backend'], 'authored_browser_checks': 7,
        'actual_reading_checks': 3, 'actual_approval_layout_checks': 3,
        'reading_browser_metrics': browser['metrics'], 'actual_answer_elapsed_ms': reading['actual_answer']['elapsed_ms'],
        'retained_transport_failure_after_committed_file': True, 'prior_harness_failure_retained': True,
        'limits': ['Only this task card is accepted; the MVP still has outstanding cards.',
            'Current three mode actions were assembled from preserved real attempts on one binary/profile: request approval committed its file but its final model reply failed with network/no HTTP status. It is not a whole-turn success. Auto/full turns completed; exact transport cause remains unknown.',
            'The earlier diagnostic-poor request failure, post-write transport failure, harness variable-shadowing interruption and browser-server timeout are all retained. No one fresh zero-failure matrix or production success-rate claim is made.',
            'A prior arbitrary invalid-ticket probe is not accepted as stale-valid-ticket evidence; actual pending tickets in the race and layout cases are used instead.',
            'Reading facts and HTTP401 are explicit authored controls. They are not business facts, memory-retrieval quality or real-login quality. The actual reading answer uses the configured Sol model.',
            'Headless rendering timings measure a 5208-character component contract, not natural native UI RSS, inference or perception performance.',
            '960x640 means an actual WebView viewport override, not a physical monitor resize. Approval contents may require panel scrolling.',
            'The dependency license inventory is frozen from actual installed files; final distribution notices are a packaging responsibility.'], 'MVP_complete': False})
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'accepted_cards': ['UIW-011'], 'MVP_complete': False}))


if __name__ == '__main__':
    main()
