"""Freeze actual default Pi background, recovery and SQLCipher queue evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/MEM/evidence-progress/background-import'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def clean_log(source, target):
    raw = (ROOT / source).read_text(encoding='utf8')
    (OUT / target).write_text('\n'.join(line for line in raw.splitlines() if not any(word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')


def counts(source):
    raw = (ROOT / source).read_text(encoding='utf8')
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    assert 'FAILED' not in raw
    return [sum(int(row[i]) for row in rows) for i in range(3)]


def main():
    if OUT.exists():
        raise SystemExit('Frozen default background evidence exists; use a new directory.')
    native = json.loads((ROOT / 'artifacts/desktop/background-memory-native.json').read_text(encoding='utf8'))
    perf = json.loads((ROOT / 'artifacts/memory/import-queue-performance.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 8 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['actual_default_native'] and native['actual_appcontainer_parser'] and native['actual_pi_ai']
    assert native['actual_model'] == 'gpt-6.1-sol' and sha(ROOT / native['binary_file']) == native['binary_sha256']
    m = native['metrics']
    assert m['actual_process_restart'] and m['successful_receipts_stable'] and m['configuration_bound_consent'] and m['memory_withdrawal_denies']
    assert len(m['after_cold']) == 2 and all(r['state'] == 'completed' and r['result']['provider'] == 'openai_codex' for r in m['after_cold'])
    assert any(r['attempt'] >= 2 for r in m['after_cold'])
    assert m['organizing_notice']['state'] == 'partial_failure' and m['organizing_notice']['completed'] == 2 and m['organizing_notice']['total'] == 3
    assert len(m['cancelled_running']) == 1 and m['cancelled_running'][0]['state'] == 'cancelled'
    assert perf['authored_metadata_rows'] == 1000 and perf['warm_samples'] == 30 and perf['extra_writes'] == 0 and perf['actual_sqlcipher']
    assert counts('.local/1116-background-memory-root-regression.log') == [25, 0, 7]
    assert counts('.local/1116-background-memory-mem-regression.log') == [38, 0, 1]
    assert counts('.local/1116-background-memory-queue-cancel-final.log') == [9, 0, 0]
    for source, marker in [('.local/1116-background-memory-clippy-final.log', 'Finished `dev` profile'),
                           ('.local/1116-background-memory-native-build.log', 'Finished `dev` profile'),
                           ('.local/1116-background-memory-ui-build-final.log', 'built in')]:
        raw = (ROOT / source).read_text(encoding='utf8')
        assert marker in raw and 'error:' not in raw
    OUT.mkdir(parents=True)
    for source, target in [('artifacts/desktop/background-memory-native.json', 'native.json'),
                           ('artifacts/desktop/background-memory-completed.png', 'completed.png'),
                           ('artifacts/desktop/background-memory-running.png', 'running.png'),
                           ('artifacts/desktop/background-memory-waiting.png', 'waiting.png'),
                           ('artifacts/desktop/background-memory-withdrawn.png', 'withdrawn.png'),
                           ('artifacts/memory/import-queue-performance.json', 'queue-performance.json'),
                           ('artifacts/desktop/background-memory-first-checkbox-failure.json', 'initial-checkbox-failure.json'),
                           ('artifacts/desktop/background-memory-first-checkbox-failure.png', 'initial-checkbox-failure.png')]:
        shutil.copyfile(ROOT / source, OUT / target)
    for source, target in [('.local/1116-background-memory-root-regression.log', 'root-tests.log'),
                           ('.local/1116-background-memory-mem-regression.log', 'memory-desktop-api-tests.log'),
                           ('.local/1116-background-memory-queue-cancel-final.log', 'final-queue-tests.log'),
                           ('.local/1116-background-memory-contracts-fixed.log', 'initial-delete-failure.log'),
                           ('.local/1116-background-memory-delete-diagnose.log', 'delete-diagnosis.log'),
                           ('.local/1116-background-memory-first-checkbox-failure.log', 'initial-native-checkbox-failure.log'),
                           ('.local/1116-background-memory-native.log', 'native-tests.log'),
                           ('.local/1116-background-memory-clippy-final.log', 'clippy.log'),
                           ('.local/1116-background-memory-native-build.log', 'native-build.log'),
                           ('.local/1116-background-memory-ui-build-final.log', 'ui-build.log')]:
        clean_log(source, target)
    files = ['Cargo.lock', 'crates/desktop-api/Cargo.toml', 'crates/desktop-api/src/lib.rs',
             'crates/memory/src/import_jobs.rs', 'crates/memory/src/lifecycle.rs', 'crates/memory/src/reassessment.rs', 'crates/memory/src/lib.rs',
             'crates/app-runtime/src/schema.rs', 'crates/app-runtime/src/imported_memory.rs', 'crates/app-runtime/src/import_memory_policy.rs',
             'crates/app-runtime/src/desktop_import_memory.rs', 'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_imports.rs',
             'crates/app-runtime/src/desktop_batch_imports.rs', 'crates/app-runtime/src/desktop_adapter.rs', 'crates/app-runtime/src/lib.rs',
             'crates/app-runtime/tests/import_memory_queue.rs', 'crates/app-runtime/tests/import_memory_permissions.rs',
             'apps/windows/src/bridge.ts', 'apps/windows/src/features/import/BatchImports.tsx', 'apps/windows/src/features/import/useImportMemory.ts',
             'apps/windows/src/features/settings/ImportMemorySettings.tsx', 'apps/windows/src/features/settings/LlmSettingsPane.tsx',
             'evals/modules/UIW/background-memory-native.cjs', 'specs/memory/import-background.md', 'tools/build/record-background-import-memory.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'native_checks_passed': 8,
               'root_tests_passed': 25, 'memory_desktop_api_tests_passed': 38, 'final_queue_tests_passed': 9,
               'unique_rust_tests_passed': 64, 'default_ignored': 8,
               'test_overlap': 'Eight final queue tests repeat Root regression cases; one cancellation case is new.',
               'actual_model': 'gpt-6.1-sol', 'actual_provider': 'openai_codex', 'binary_sha256': native['binary_sha256'],
               'actual_process_restart': True, 'completed_receipts_unchanged': True, 'interrupted_attempt_increased': True,
               'running_progress_ipc': m['running_progress_ipc'], 'completed_progress_ipc': m['completed_progress_ipc'],
               'queue_performance': perf, 'queue_performance_gate': 'constant-positive authored contract control, not Root source validation',
               'actual_model_receipts': m['after_cold'], 'physical_reused_chunks_in_native_run': sum(r['result']['reused_chunks'] for r in m['after_cold']),
               'explicit_consent_verified': True, 'configuration_change_disables_old_consent': True,
               'cancelled_running_job_suppresses_late_completion': True, 'memory_withdrawal_denies': True,
               'parse_failure_not_counted_as_memory_success': True, 'source_delete_and_capacity_contracts_passed': True,
               'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['One real public document, two authored controls and one malformed file; not general model quality coverage.',
                          'Actual cold run resumed a started document; no completed chunk existed within that interrupted document. Chunk reuse is verified separately by SQLCipher contracts.',
                          '1000-row measurements use a contract source gate and do not measure actual model inference or OS-cold I/O.',
                          'Only the configured built-in Pi executes background work; other selected proxies wait rather than silently falling back.',
                          'Existing local assignment analysis is a separate stage; full work understanding and graph fact/entity integration remain.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    print(json.dumps({k: v for k, v in metrics.items() if k not in ['actual_model_receipts', 'queue_performance']}))


if __name__ == '__main__':
    main()
