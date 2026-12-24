"""Freeze EXE-006 actual adapter runs separately from the earlier progress."""
from datetime import datetime, timezone, timedelta
from pathlib import Path
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/execution/unified-delivery'
DEST = ROOT / 'evals/modules/EXE/evidence/unified-delivery'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')


def log(name):
    raw = (ROOT / '.local' / name).read_bytes()
    text = raw.decode('utf-16') if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else raw.decode('utf-8', errors='replace')
    return '\n'.join(line for line in text.splitlines() if len(line) < 1400 and not any(
        part in line for part in ['LNK4099', 'linker stdout:', 'libopenssl_sys-'])) + '\n'


def main():
    assert not DEST.exists(), 'retain original acceptance evidence'
    native = {}
    binary = sha(ROOT / 'target/debug/memoweave-desktop.exe')
    for name, temporary in [('pi-published-r1-final', True), ('pi-published-long-term-final', False)]:
        result = read(BASE / name / 'metrics.json')
        assert result['passed'] and not result['errors'] and not result['page_errors']
        assert result['model'] == 'gpt-6.1-sol' and result['actual_native_root'] and result['actual_Pi']
        assert result['actual_saved_copy_published'] and result['input_seal_present']
        assert result['native_session_closed'] and result['closed_session_unavailable']
        assert result['independent_copy_survives_session_close']
        assert result['no_tool_no_extra_file_receipt'] and result['matched_original_terms']
        assert result['file']['publication']['state'] == 'saved_copy'
        assert result['file']['publication']['temporary'] == temporary
        assert result['file']['publication']['work_event'] and result['file']['publication']['source']
        assert sha(BASE / name / 'actual-pi-copy.md') == result['file']['sha256']
        assert read(BASE / name / 'input.json')['binary_sha256'] == binary
        native[name] = result
    external = read(BASE / 'external-final/result.json')
    false_claim = read(BASE / 'pi-false-claim-final/metrics.json')
    assert false_claim['passed'] and not false_claim['errors'] and not false_claim['page_errors']
    assert false_claim['no_actual_file'] and false_claim['no_artifact_receipt'] and false_claim['no_saved_copy_display']
    assert read(BASE / 'pi-false-claim-final/input.json')['binary_sha256'] == binary
    assert external['actual_codex'] and external['actual_policy_budget_gateway']
    assert len(external['verified_files']) == len(external['registered']) == 2
    assert not external['externally_delivered']
    for receipt in external['verified_files']:
        assert receipt['input_binding_sha256'] and sha(BASE / 'external-final' / receipt['leaf_name']) == receipt['sha256']
    counts = []
    for name in ['1118-exe006-publication-tests-final-3.log', '1118-exe006-publication-file-tests.log']:
        counts.extend(re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', log(name)))
    assert sum(int(row[0]) for row in counts) == 83 and all(row[1] == '0' for row in counts)
    assert sum(int(row[2]) for row in counts) == 39
    assert '1 passed; 0 failed' in log('1118-exe006-actual-external-final.log')
    assert 'Finished' in log('1118-exe006-publication-strict-final.log')
    assert 'error:' not in log('1118-exe006-publication-strict-final.log')
    assert 'Finished' in log('1118-exe006-publication-native-build-final.log')
    stage = ROOT / '.local' / ('exe006-final-evidence-' + uuid.uuid4().hex)
    stage.mkdir()
    for name in ['pi-published-r1-final', 'pi-published-long-term-final', 'pi-false-claim-final', 'external-final']:
        shutil.copytree(BASE / name, stage / name)
    # Preserve the first real publication separately; it used an earlier binary.
    shutil.copytree(BASE / 'pi-published-r1', stage / 'first-publication-r1')
    shutil.copyfile(BASE / 'current-external-handshake-under-runner.json', stage / 'external-handshake.json')
    names = [
        '1118-exe006-publication-tests-final-3.log', '1118-exe006-publication-file-tests.log',
        '1118-exe006-publication-strict.log', '1118-exe006-publication-strict-final.log',
        '1118-exe006-publication-native-build-final.log', '1118-exe006-actual-external-final.log',
        '1118-exe006-pi-published-r1-final.log', '1118-exe006-pi-published-long-term-final.log',
        '1118-exe006-pi-false-claim-final.log',
        '1118-exe006-publication-boundaries.log', '1118-exe006-publication-schemas.log',
        '1118-exe006-publication-types.log', '1118-exe006-publication-frontend.log',
        '1118-exe006-publication-plan.log',
        '1118-exe006-default-publication-tests.log', '1118-exe006-default-publication-tests-2.log',
        '1118-exe006-publication-tests-final-2.log',
    ]
    for name in names:
        (stage / name).write_text(log(name), encoding='utf-8')
    paths = [
        'crates/execution/src/copy_proof.rs', 'crates/execution/src/artifacts.rs',
        'crates/execution/tests/copy_proof.rs', 'crates/execution/tests/artifacts.rs',
        'crates/app-runtime/src/artifact_admission.rs', 'crates/app-runtime/src/artifact_registration.rs',
        'crates/app-runtime/src/native_copy_publication.rs', 'crates/app-runtime/src/desktop_copy_publication_tests.rs',
        'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/pi_files.rs', 'crates/app-runtime/src/pi_documents.rs',
        'crates/app-runtime/src/pi_query.rs', 'crates/app-runtime/src/pi_windows.rs',
        'crates/app-runtime/src/temporary_runs.rs', 'crates/app-runtime/tests/artifact_handoff.rs',
        'crates/desktop-api/src/lib.rs', 'apps/windows/src/bridge.ts',
        'apps/windows/src/features/chat/BuiltinToolApproval.tsx',
        'evals/modules/EXE/unified-pi-native.cjs', 'tools/build/record-unified-copy-evidence.py',
        'evals/modules/EXE/false-copy-claim-native.cjs',
        'specs/execution/unified-copy-verification.md',
    ]
    write(stage / 'source-sha256.json', {name: sha(ROOT / name) for name in paths})
    metrics = {
        'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(),
        'task': 'EXE-006', 'status': 'done', 'accepted': True, 'MVP_complete': False,
        'actual_native_binary_sha256': binary, 'model': 'gpt-6.1-sol',
        'ordinary_unique_Rust_passed': 83, 'default_ignored_Rust': 39,
        'explicit_actual_external_Rust_functions': 1, 'ignored_not_run_in_this_increment': 38,
        'actual_Pi_verified_files': 2, 'actual_Pi_SavedCopy_events': 2,
        'actual_external_verified_files': 2, 'actual_external_SavedCopy_events': 2,
        'V1': 'Both actual adapters independently reopen files and bind native input dependencies before SavedCopy.',
        'V2': 'An actual native Pi false-save-claim answer creates no file, artifact receipt or success display; forged metadata rejected in default Root.',
        'V3': 'Real file collision/partial/withdrawal controls and Root cancellation/input-race/lifecycle tests reject false completion.',
        'external_elapsed_seconds': external['elapsed_seconds'],
        'native_whole_harness_wall_seconds_from_record_timestamps': {
            name: round((BASE / name / 'metrics.json').stat().st_mtime - (BASE / name / 'input.json').stat().st_mtime, 3)
            for name in native
        },
        'limits': [
            'SavedCopy proves a local independent copy, never external delivery, user authorship or business completion.',
            'Pi reads a real public settings-search document; external input is an explicitly authored public fictional goal.',
            'File faults and lifecycle controls use actual NTFS/SQLCipher with authored inputs, not model quality benchmarks.',
            'Native wall intervals use recorded-file timestamps and include startup, two model turns, UI observations and closure; one sample per scope, no module latency or percentile claim.',
            'Multiple unrelated R1 scopes and unregistered window/control inputs leave publication pending.',
            'A pure request without registered sources currently receives an explicit session-only record even with memory enabled.',
            'Protected legacy proofs without a file hash remain unreadable pending actual re-verification.',
            'Managed-copy dependency recursion is bounded at 16 and rejects deeper chains.',
            'External actual preparation uses the production dispatcher; setup dispatcher is an identified contract fixture.',
            'Native session closure and independent file survival are actual IPC/filesystem observations; RAM erasure is separately verified in Root tests.',
            'Earlier failures and first-publication binary remain separate from final runs; previous progress evidence is unchanged.',
        ],
    }
    write(stage / 'metrics.json', metrics)
    DEST.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(DEST)
    print(json.dumps({key: metrics[key] for key in ['task', 'status', 'accepted', 'ordinary_unique_Rust_passed', 'actual_Pi_SavedCopy_events', 'actual_external_SavedCopy_events', 'MVP_complete']}))


if __name__ == '__main__':
    main()
