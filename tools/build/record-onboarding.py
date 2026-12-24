"""Freeze actual UIW-015 guide, recovery and failure evidence exactly once."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import socket
import uuid
import psutil

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/desktop'
FINAL = ROOT / 'evals/modules/UIW/evidence/onboarding'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main():
    assert not FINAL.exists(), 'Never overwrite frozen evidence'
    native = read(BASE / 'onboarding-after-journal/native.json')
    ux = read(BASE / 'onboarding-ux/native.json')
    corruption = read(BASE / 'onboarding-corrupt/native.json')
    inspection = read(BASE / 'onboarding-inspection/native.json')
    race = read(BASE / 'onboarding-race-browser-tauri-contract/browser.json')
    old = read(BASE / 'onboarding/native.json')
    recovered = read(BASE / 'onboarding-repair/recovered-originals.json')
    assert native['complete'] and native['actors_closed'] and len(native['checks']) == 8
    assert not native['page_errors'] and native['prior_failure']['sha256'] == sha(BASE / 'onboarding/native.json')
    assert native['skip']['progress']['dismissed'] and native['skip']['progress']['steps'] == ['skipped'] * 4
    assert native['skip']['before']['model']['choice'] is None and not native['skip']['before']['memory']['enabled']
    assert native['partial_reopen']['progress']['step'] == 2
    assert native['partial_reopen']['source_projection'] == native['import']['source_projection']
    assert len(native['import']['source_projection']['event_ids']) == 1 and len(native['import']['source_projection']['graph_node_ids']) == 2
    assert not native['import']['automatic_model_processing_enabled']
    assert native['finished_partial']['steps'] == ['read', 'read', 'skipped', 'read']
    assert native['offline']['progress']['dismissed']
    assert corruption['complete'] and corruption['actors_closed'] and len(corruption['checks']) == 2
    assert corruption['corruption']['raw_corruption_not_overwritten'] and corruption['corruption']['no_memory_model_or_capture_grant']
    assert corruption['native_invoke_descriptor'] == {'writable': False, 'configurable': False}
    assert inspection['complete'] and inspection['actor_closed'] and len(inspection['checks']) == 2
    assert inspection['prior_native_sha256'] == sha(BASE / 'onboarding-after-journal/native.json')
    assert race['complete'] and len(race['checks']) == 3 and not race['page_errors']
    assert ux['actors_closed'] and len(ux['checks']) == 2 and ux['error']
    assert old['actors_closed'] and len(old['checks']) == 3 and old['error']
    assert recovered['actual_default_Root'] and recovered['source_revision_preserved'] and recovered['reimports'] == recovered['model_calls'] == 0
    assert recovered['cold_reopens'] == 2 and recovered['actual_original_verified']['source']['revision']['number'] == 2
    assert recovered['actual_original_verified']['batch']['receipt_recovered']
    original = ROOT / 'data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md'
    assert sha(original) == native['import']['sha256'] == recovered['actual_original_verified']['raw_sha256']
    assert sha(original) == 'a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3'
    binary = sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert binary == '7f3ba58c5e21d284a42269e33a50e777e4ca380746e14fdb074b921099ee5927'
    assert all(v['binary_sha256'] == binary for v in native['profiles'].values())
    assert corruption['binary_sha256'] == inspection['binary_sha256'] == binary

    folders = {str((ROOT / p['folder']).resolve()).lower() for p in native['profiles'].values()}
    folders.update(str((ROOT / v['profile']).resolve()).lower() for v in [ux, corruption])
    live = []
    workers = []
    actors = []
    unavailable = 0
    actor_names = {'onboarding-native.cjs', 'onboarding-ux-native.cjs', 'onboarding-corrupt-native.cjs', 'onboarding-inspect-native.cjs', 'onboarding-race-browser.cjs'}
    for proc in psutil.process_iter(['pid', 'name', 'exe', 'cmdline']):
        try:
            exe = (proc.info['exe'] or '').lower()
            argv = proc.info['cmdline'] or []
            command = ' '.join(argv).lower()
            unavailable += int(not exe or not argv)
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
    for port in [19352, 19353, 19354, 19355, 1437]:
        with socket.socket() as client:
            client.settimeout(.2)
            if client.connect_ex(('127.0.0.1', port)) == 0:
                ports.append(port)
    assert not live and not workers and not actors and not ports
    stage = ROOT / '.local' / ('onboarding-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    for name in ['onboarding', 'onboarding-before-journal-diagnostic-2', 'onboarding-repair', 'onboarding-after-journal',
                 'onboarding-ux', 'onboarding-corrupt', 'onboarding-inspection', 'onboarding-race-browser', 'onboarding-race-browser-tauri-contract']:
        shutil.copytree(BASE / name, stage / name)
    shutil.copyfile(original, stage / 'FancyZones-DCR.md')
    shutil.copyfile(ROOT / 'data/public/raw/microsoft-PowerToys/LICENSE', stage / 'PowerToys-LICENSE')

    def log(name):
        raw = (ROOT / '.local' / name).read_bytes()
        body = raw.decode('utf16' if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else 'utf-8-sig', errors='replace')
        (stage / name).write_text('\n'.join(line for line in body.splitlines() if len(line) < 2000 and not any(t in line for t in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return body

    totals = []
    for name in ['1117-onboarding-journal-root-tests.log', '1117-single-import-provider-tests-2.log', '1117-onboarding-journal-consumers.log', '1117-onboarding-journal-bridge-tests.log']:
        totals += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(name))
    assert sum(int(n) for n, _ in totals) == 51 and sum(int(n) for _, n in totals) == 38
    assert '2 passed; 0 failed' in log('1117-single-import-root-actual.log')
    assert 'Finished `dev` profile' in log('1117-onboarding-journal-clippy.log')
    assert 'Finished `dev` profile' in log('1117-onboarding-journal-build.log')
    assert not log('1117-onboarding-journal-types.log').strip()
    assert 'built in' in log('1117-onboarding-journal-vite.log')
    for name in ['1117-onboarding-root-check.log', '1117-onboarding-native.log', '1117-onboarding-clippy.log',
                 '1117-single-import-journal-check.log', '1117-single-import-journal-check-2.log', '1117-single-import-provider-tests.log',
                 '1117-onboarding-after-journal-native.log', '1117-onboarding-ux-native.log', '1117-onboarding-corrupt-native.log',
                 '1117-onboarding-inspection.log', '1117-onboarding-race-browser.log', '1117-onboarding-race-browser-tauri-contract.log',
                 '1117-onboarding-journal-boundaries.log', '1117-onboarding-journal-schemas.log', '1117-onboarding-journal-plan.log']:
        log(name)
    reviewed = ['onboarding-after-journal/welcome.png', 'onboarding-after-journal/actual-material-import.png',
                'onboarding-after-journal/partial-reopened-interface.png', 'onboarding-after-journal/offline-model-can-skip.png',
                'onboarding-inspection/settled-material-after-reopen.png', 'onboarding-ux/minimum-welcome.png',
                'onboarding-ux/minimum-step-controls.png', 'onboarding-corrupt/corrupt-guide-can-skip.png']
    write(stage / 'manual-review.json', {'recorded_at': datetime.now().astimezone().isoformat(),
        'actually_viewed': {name: sha(BASE / name) for name in reviewed},
        'limits': 'The first material screenshot precedes its batch-summary poll; final parsed=1/pending=0 is independently checked in the settled inspection screenshot. Contract browser data is not native Core evidence.'})
    sources = ['apps/windows/src/main.tsx', 'apps/windows/src/bridge.ts', 'apps/windows/src/features/onboarding/useOnboarding.ts',
        'apps/windows/src/features/onboarding/OnboardingPanel.tsx', 'apps/windows/src/features/onboarding/onboarding.css',
        'apps/windows/src/features/import/BatchImports.tsx', 'apps/windows/src/features/events/EventReader.tsx',
        'crates/desktop-api/src/lib.rs', 'crates/app-runtime/src/desktop_onboarding.rs', 'crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_adapter.rs', 'crates/app-runtime/src/desktop_imports.rs', 'crates/app-runtime/src/desktop_batch_imports.rs',
        'crates/app-runtime/src/session_import_activity.rs', 'crates/app-runtime/src/desktop_import_activity.rs',
        'crates/app-runtime/src/desktop_single_journal_tests.rs', 'crates/app-runtime/tests/desktop_onboarding.rs',
        'crates/ingestion/src/batch_jobs.rs', 'crates/ingestion/src/recovered_import_receipts.rs', 'crates/ingestion/tests/batch_jobs.rs',
        'evals/modules/UIW/onboarding-native.cjs', 'evals/modules/UIW/onboarding-ux-native.cjs', 'evals/modules/UIW/onboarding-corrupt-native.cjs',
        'evals/modules/UIW/onboarding-inspect-native.cjs', 'evals/modules/UIW/onboarding-race-browser.cjs',
        'evals/modules/UIW/fixtures/onboarding-race.tsx', 'specs/desktop-ui/onboarding.md', 'specs/ingestion/import-activities.md', 'tools/build/record-onboarding.py']
    write(stage / 'source-sha256.json', {name: sha(ROOT / name) for name in sources})
    write(stage / 'process-census.json', {'matching_live_owned_app_or_WebView_processes': live, 'live_Pi_host_workers': workers,
        'live_test_actors': actors, 'listening_test_ports': ports, 'unreadable_process_metadata_count': unavailable,
        'scope': 'Executable/command-line and port census after owned actor cleanup; not a Windows kernel-handle proof.', 'unrelated_processes_stopped': False})
    write(stage / 'metrics.json', {'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'UIW-015', 'card_status': 'done',
        'accepted_cards': ['UIW-015'], 'binary_sha256': binary, 'ordinary_unique_Rust_passed': 51, 'default_ignored_Rust': 38,
        'current_explicit_actual_Root_functions_passed': 2, 'ignored_not_run_in_this_increment': 36,
        'actual_main_guide_checks': 8, 'actual_minimum_and_navigation_checks_in_retained_partial_actor': 2,
        'actual_corrupt_progress_checks': 2, 'actual_settled_inspection_checks': 2, 'authored_IPC_order_contract_checks': 3,
        'configured_model': 'gpt-6.1-sol', 'actual_generative_model_calls': 0, 'actual_unlistening_loopback_probe': True,
        'original_import_failure_retained': True, 'old_original_reimports': 0, 'old_original_cold_reopens': 2,
        'source_projection': native['import']['source_projection'], 'limits': [
            'This accepts only UIW-015. The full MVP still has outstanding cards.',
            'Codex login selection is actual model configuration, not a generative-quality result. The explicit local probe targets an unlistening loopback port; no remote inference, OS permission-denial dialog or natural cold-model latency is claimed.',
            'The original real single-file import failure is preserved, and its existing original was recovered through metadata only. A separate fresh full GUI matrix passed after the producer fix.',
            'The native delay controller could not override immutable Tauri invoke and timed out after two passed UX checks. The three response-order checks use explicit authored IPC contract data and are not called native Core passes.',
            'Actual corrupt progress is a deliberately damaged UI-only file in a disposable owned profile, not a credential or user document. The original encrypted UI progress was copied before the control write.',
            'Minimum layout uses an actual WebView2 960x640 viewport override, not a physical monitor resize. Source field availability tests here cover imported files, not the full UIW-003 voice/screen/multiple-source matrix.',
            'Legacy receipt repair is a bounded scan of at most 64 unjournaled source rows per call and only repairs permitted terminal native receipts. It does not infer unknown original action IDs, modification times, parser durations or business occurrence time.',
            'Earlier missing-enum-consumer/field/dependency/signature compilation failures, the initial contract fixture missing its Tauri marker, and the user-paused strict run are retained alongside the final passing checks.'
        ], 'MVP_complete': False})
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'accepted_cards': ['UIW-015'], 'MVP_complete': False}))


if __name__ == '__main__':
    main()
