"""Freeze the native UIA provider; default Pi controls and AGT-004 remain open."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/EXE/evidence-progress/window-controls-provider'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')


def main():
    assert not FINAL.exists(), 'Frozen evidence is immutable; use another increment.'
    source = ROOT / 'artifacts/execution/window-controls'
    controls, cancel, browser = (read(source / name) for name in
        ['native-controls.json', 'native-cancel.json', 'browser.json'])
    assert controls['five_action_patterns_independently_verified']
    assert controls['changed_helper_before_spawn_denied'] and controls['read_samples'] == 30
    assert controls['password_hidden_offscreen_excluded'] and controls['forged_descriptor_unchanged_state']
    assert cancel['helper_kill_and_wait'] and cancel['cancellation_ms'] < 2000
    assert browser['actual_Chrome'] and browser['actual_native_UIA_actions']
    assert not browser['CDP_or_browser_script_for_control'] and browser['actual_link_navigation_verified']
    assert browser['independent_loopback_HTTP_submission']['name'] == 'Public FancyZones browser draft 😀'
    assert browser['hidden_browser_denied'] and browser['password_hidden_excluded']
    assert all(x['actual_model_requests'] == 0 and not x['whole_card_accepted'] for x in [controls, cancel, browser])
    processes = read(ROOT / '.local/1117-window-controls-processes.json')
    assert processes['actual_process_table'] and processes['matched_count'] == 0
    out = ROOT / '.local' / f'window-control-freeze-{uuid.uuid4()}'
    out.mkdir()
    for name in ['native-controls.json', 'native-cancel.json', 'browser.json']:
        shutil.copyfile(source / name, out / name)
    write(out / 'processes-after.json', processes)

    def log(name, target):
        raw = (ROOT / '.local' / name).read_bytes()
        try:
            text = raw.decode('utf-8')
        except UnicodeDecodeError:
            # Windows PowerShell compiler diagnostics can contain OEM bytes
            # mixed into the Rust log. Preserve exact bytes as well as the
            # explicitly lossy, readable UTF-8 rendition.
            text = raw.decode('utf-8', errors='replace')
            (out / (target + '.raw')).write_bytes(raw)
            write(out / (target + '.encoding.json'), {'mixed_windows_stderr': True,
                'readable_decode': 'utf-8 with replacement; exact bytes retained',
                'raw_sha256': hashlib.sha256(raw).hexdigest()})
        (out / target).write_text('\n'.join(line for line in text.splitlines()
            if len(line) < 2000 and not any(term in line for term in
            ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf-8')
        return text

    assert '3 passed; 0 failed' in log('1117-window-controls-final-source.log', 'actual-native-tests.log')
    normal = log('1117-window-controls-regressions.log', 'normal-tests.log')
    assert 'test result: FAILED' not in normal
    import re
    counts = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', normal)
    assert sum(int(row[0]) for row in counts) == 29
    assert 'Finished `dev` profile' in log('1117-window-controls-clippy.log', 'clippy.log')
    for name, target in [
        ('1117-window-controls-native.log', 'initial-unavailable-fixture-type.log'),
        ('1117-window-controls-fixture-fixed.log', 'initial-fixture-missing-assembly.log'),
        ('1117-window-controls-accessibility-fixed.log', 'first-native-success.log'),
        ('1117-window-controls-browser.log', 'first-browser-success.log'),
        ('1117-window-controls-clippy-initial.log', 'initial-unit-expression-clippy.log'),
    ]:
        log(name, target)
    binary = ROOT / 'target/debug/window-control-worker.exe'
    public = ROOT / 'data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md'
    assert sha(public) == 'a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3'
    sources = [
        'crates/execution/src/window_control.rs', 'crates/execution/src/window_control_native.rs',
        'crates/execution/src/window_control_client.rs', 'crates/execution/src/bin/window-control-worker.rs',
        'crates/execution/src/lib.rs', 'crates/execution/Cargo.toml', 'Cargo.lock',
        'crates/execution/tests/window_controls.rs', 'crates/execution/tests/cases/window_control_browser.rs',
        'evals/modules/EXE/window-controls-fixture.ps1', 'specs/execution/window-controls.md',
        'specs/common/module-registry.json', 'docs/任务卡/_data/registry.json', 'tools/build/record-window-controls.py',
    ]
    write(out / 'source-sha256.json', {path: sha(ROOT / path) for path in sources})
    write(out / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'consumer_task': 'AGT-004',
        'provider_module': 'EXE', 'actual_native_checks': 3, 'ordinary_rust_passed': 29,
        'ordinary_ignored': sum(int(row[2]) for row in counts), 'ignored_not_run': sum(int(row[2]) for row in counts) - 3,
        'strict_clippy_all_targets_including_Root': True, 'helper_sha256': sha(binary),
        'public_document_sha256': sha(public), 'actual_model_requests': 0,
        'native_actions_independently_verified': ['set_value', 'invoke', 'toggle', 'select', 'scroll_down'],
        'read_samples': 30, 'read_p50_ms': controls['read_p50_ms'], 'read_p95_ms': controls['read_p95_ms'],
        'cancellation_single_ms': cancel['cancellation_ms'], 'timeout_single_ms': cancel['timeout_ms'],
        'configured_timeout_ms': 250, 'blocking_target_provider_ms': 5000,
        'browser_single_task_ms': browser['elapsed_ms'], 'observed_processes_after': 0,
        'whole_card_accepted': False, 'MVP_complete': False,
        'limits': [
            'Provider only; default Root/Pi control tools, explicit window-control consent, opaque per-question controls and permission matrix are not wired yet.',
            'Native tests use an explicitly authored WinForms application and separate Chrome loopback page containing the pinned MIT specification plus controlled form. No natural-work quality or arbitrary-application compatibility score.',
            'Window lease/visibility are actual native SCR calls. Test gate closures are explicit provider controls, not real production POL permission tests.',
            'Browser actions use UIA with independent HTTP submission/navigation checks. The page handler is fixture application code, not injected browser automation or CDP.',
            'Only the independently owned fixtures are brought topmost; production does not ignore visibility failures or promote user windows.',
            'Returned labels are accessibility metadata, not literal OCR quotes or adopted memory. Password Values, hidden/offscreen controls and document Text are not read.',
            'Successful dispatch requires a new observation and independent verification; generic application side effects cannot be rolled back. Lost action replies are OutcomeUnknown and must not silently retry.',
            'Configured timeout starts in the helper monitoring loop; measured full invocation includes hashing/launch/native checks. Cancellation and timeout are single samples, not p95.',
            'Thirty helper observations include fixed executable hashing, process launch, native gates, UIA and pipe joins; no model/GPU or whole-desktop SLA.',
            'Remote target Name getter can finish after the owned client helper is terminated. Targets are independent applications, not detached owned helpers.',
            'No global keys, pointer, clipboard or script fallback; unsupported custom-drawn controls and additional browser behavior remain open.',
        ],
    })
    out.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'actual_native': 3,
        'ordinary': 29, 'whole_card_accepted': False}))


if __name__ == '__main__':
    main()
