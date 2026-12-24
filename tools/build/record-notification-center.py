"""Freeze UIW-010's authored UI scale input and separate genuine Root checks."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT/'artifacts/desktop/notification-center'
OUT = ROOT/'evals/modules/UIW/evidence-progress/notification-center'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(file):
    return json.loads(file.read_text(encoding='utf8'))


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf8')


def read_log(file):
    raw = file.read_bytes()
    return raw.decode('utf16' if raw.startswith(b'\xff\xfe') else 'utf-8-sig')


def main():
    assert not OUT.exists(), 'Existing frozen evidence must not be overwritten.'
    scale, workspace, native = [read(SOURCE/file) for file in ['native.json', 'workspace.json', 'root/native.json']]
    for report, count in [(scale, 8), (workspace, 3), (native, 11)]:
        assert len(report['checks']) == count and all(c['passed'] for c in report['checks'])
        assert not report['errors']
        assert sha(ROOT/report['binary_file']) == report['binary_sha256']
    assert scale['authored_ui_contract'] and not scale['production_root'] and not scale['actual_model_inference']
    assert scale['actual_ntf_center'] and scale['actual_windows_uia']
    assert workspace['actual_default_root'] and not workspace['authored_ui_contract']
    assert native['actual_default_root'] and native['actual_pi_ai'] and native['actual_local_asr']
    assert workspace['binary_sha256'] == native['binary_sha256']
    s, w, n = scale['metrics'], workspace['metrics'], native['metrics']
    assert s['uia']['list_items'] == s['ax_named_items'] == s['keyboard_rows'] == 100
    assert len(s['initial_snapshot']['items']) == s['initial_snapshot']['unread'] == 100
    assert s['narrow']['viewport']['width'] == 960 and s['narrow']['viewport']['height'] == 640
    assert s['narrow']['work']['right'] < s['narrow']['panel']['x']
    assert s['retry']['attempt'] == 2 and s['retry']['state'] == 'failed'
    assert s['retry']['id'] == s['dismissed_id']
    assert s['snapshot_ms']['samples'] == 30 and s['open_close_ms']['samples'] == 100
    curve = s['resource_curve']
    assert [p['cycle'] for p in curve] == [0, 20, 40, 60, 80, 100]
    assert curve[0]['nodes'] == curve[-1]['nodes'] and curve[0]['jsEventListeners'] == curve[-1]['jsEventListeners']
    assert curve[-1]['heap']-curve[0]['heap'] < 12*1024*1024
    assert w['failure']['state'] == 'failed' and w['native_uia']['list_items'] == 1
    g = w['geometry']
    assert g['viewport'] == {'width': 960, 'height': 640}
    assert g['input']['right'] < g['panel']['x'] and g['send']['right'] < g['panel']['x']
    assert g['send']['bottom'] < g['footer']['y'] and g['input']['width'] > 280
    assert n['actual_model']['provider'] == 'openai_codex' and n['actual_model']['model'] == 'gpt-6.1-sol'
    assert (n['import_partial']['completed'], n['import_partial']['total']) == (3, 3)
    assert (n['memory_partial']['completed'], n['memory_partial']['total']) == (2, 3)
    assert all(row['state'] not in ['running', 'queued', 'cancelling'] for row in n['after_withdrawal']['items'])
    rust_log = (ROOT/'.local/1116-notification-docked-bridge-tests.log').read_text(encoding='utf8')
    rust = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', rust_log)
    rust_counts = [sum(int(row[i]) for row in rust) for i in range(3)]
    assert rust_counts == [3, 0, 0]
    logs = [
        ('1116-notification-docked-ui-uia-build.log', 'ui-build.log', 'built in'),
        ('1116-notification-docked-native-build.log', 'ui-contract-build.log', 'Finished `dev` profile'),
        ('1116-notification-docked-root-build.log', 'production-build.log', 'Finished `dev` profile'),
        ('1116-notification-docked-final-native-test.log', '100-row-native.log', 'PASS'),
        ('1116-notification-docked-root-test.log', 'production-native.log', 'PASS'),
        ('1116-notification-workspace-native.log', 'workspace-native.log', 'PASS'),
        ('1116-notification-docked-bridge-tests.log', 'ipc-tests.log', 'test result: ok.'),
        ('1116-notification-docked-clippy.log', 'clippy.log', 'Finished `dev` profile'),
    ]
    for source, _, marker in logs:
        raw = read_log(ROOT/'.local'/source)
        assert marker in raw and 'error:' not in raw and 'FAILED' not in raw, source
    OUT.mkdir(parents=True)
    write(OUT/'100-row-native.json', scale)
    write(OUT/'workspace-native.json', workspace)
    write(OUT/'production-native.json', native)
    screenshots = [f'{name}.png' for name in [
        '100-wide', '100-narrow-scrolled', 'keyboard-last-row', 'retry-forced-colors',
        'read-error', 'after-100-cycles', 'workspace-960-input', 'workspace-960-restored']]
    screenshots += [f'root/native-{name}.png' for name in ['mixed-media', 'memory-partial', 'withdrawn']]
    for file in screenshots:
        shutil.copyfile(SOURCE/file, OUT/Path(file).name)
    for source, name, _ in logs:
        raw = read_log(ROOT/'.local'/source)
        (OUT/name).write_text('\n'.join(line for line in raw.splitlines() if not any(
            word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:']))+'\n', encoding='utf8')
    for extension in ['json', 'png']:
        shutil.copyfile(SOURCE/('first-uia-list-failure.'+extension), OUT/('first-uia-script-encoding-failure.'+extension))
    shutil.copyfile(ROOT/'.local/1116-notification-docked-native-test.log', OUT/'first-uia-script-encoding-failure.log')
    sources = [
        'apps/windows/src/main.tsx', 'apps/windows/src/style.css',
        'apps/windows/src/features/notifications/NotificationCenter.tsx',
        'apps/windows/src/features/notifications/notifications.css', 'apps/windows/src/bridge.ts',
        'apps/windows/src-tauri/examples/notification-contract.rs', 'apps/windows/src-tauri/src/lib.rs',
        'apps/windows/src-tauri/src/main.rs', 'apps/windows/src-tauri/tauri.conf.json',
        'apps/windows/src-tauri/Cargo.toml', 'apps/windows/src-tauri/tests/bridge.rs',
        'crates/notifications/src/lib.rs', 'crates/desktop-api/src/lib.rs',
        'evals/modules/UIW/notification-accessibility.ps1', 'evals/modules/UIW/notification-center-native.cjs',
        'evals/modules/UIW/notification-workspace-native.cjs', 'evals/modules/NTF/native-notifications.cjs',
        'specs/desktop-ui/notification-center.md', 'specs/desktop-ui/shell.md',
        'tools/build/record-notification-center.py',
    ]
    write(OUT/'source-sha256.json', {file: sha(ROOT/file) for file in sources})
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(), 'card': 'UIW-010',
        'card_acceptance': 'Implemented and self-reviewed by Codex; V1 V2 V3 only.',
        'actual_root_main_scenarios': 11, 'actual_root_workspace_checks': 3,
        'workspace_setup_overlap': 'First workspace check repeats the unsupported SDK-model failure as setup; only two additional workspace interaction cases.',
        'authored_100_row_native_scenarios': 8, 'rust': rust_counts,
        'root_binary_sha256': native['binary_sha256'], 'ui_contract_binary_sha256': scale['binary_sha256'],
        'actual_windows_uia_rows': 100, 'actual_ax_rows': 100, 'keyboard_rows': 100,
        'minimum_client_size': [960, 640], 'input_width_with_panel': g['input']['width'],
        'read_ended_total': [3, 3], 'memory_completed_total': [2, 3],
        '100_item_snapshot_ms': s['snapshot_ms'], 'open_close_cycle_ms': s['open_close_ms'],
        'resource_curve': curve, 'post_gc_heap_delta_bytes': curve[-1]['heap']-curve[0]['heap'],
        'screenshots_reviewed': [Path(p).name for p in screenshots], 'MVP_complete': False,
        'limits': [
            '100 notices are explicitly authored UI input through a real Center, not 100 real work jobs.',
            'Production Root tests use genuine public media and actual Pi/Codex model; the invalid PDF is authored.',
            '65-second input is public speech replay; it is not a natural recording or an ASR-quality benchmark.',
            'Workspace failure is a real unsupported SDK model, not an actual paid-service outage.',
            'Workspace valid-model draft stays unsent; it is not an additional successful model inference.',
            'Debug native latency, GC heap/DOM/listeners and 100 cycles are local observations, not native total RSS, release performance or a general memory/perception SLA.',
            'Final 100-row interaction run overlaps the scoped Clippy compilation; report includes that load.',
            'Source control positions are verified; global pause/recording capabilities remain with their own cards.',
            'OS Toast, release packaging, other remaining cards and complete MVP are not accepted by this card.',
        ],
    }
    write(OUT/'metrics.json', metrics)
    print(json.dumps({k: v for k, v in metrics.items() if k not in ['resource_curve', 'screenshots_reviewed', 'limits']}, ensure_ascii=False))


if __name__ == '__main__':
    main()
