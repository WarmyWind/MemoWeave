"""Freeze POL-006's real adapter/host checks and current native consumer regressions."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/POL/evidence-progress/shared-execution'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(file):
    return json.loads(file.read_text(encoding='utf8'))


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def text_log(name):
    return (ROOT / '.local' / name).read_text(encoding='utf8')


def rust(name, expected):
    text = text_log(name)
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', text)
    assert rows and sum(int(row[0]) for row in rows) == expected
    assert all(int(row[1]) == 0 for row in rows) and 'FAILED' not in text
    return text


def executing_binary(text):
    match = re.search(r'\((target[\\/]debug[\\/]deps[\\/][^)]+\.exe)\)', text)
    assert match, 'Executing test binary is required.'
    file = ROOT / match[1].replace('\\', '/')
    return {'file': file.relative_to(ROOT).as_posix(), 'sha256': sha(file)}


def clean(name, output):
    output.write_text('\n'.join(line for line in text_log(name).splitlines() if not any(
        marker in line for marker in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')


def main():
    if OUT.exists():
        raise SystemExit('Frozen evidence exists; record the next increment separately.')
    matrix = read(ROOT / 'artifacts/policy/adapter-matrix.json')
    stop = read(ROOT / 'artifacts/policy/actual-process-stop.json')
    native = read(ROOT / 'artifacts/policy/native/native.json')
    assert matrix['complete'] and stop['complete']
    assert matrix['actual_model'] == stop['actual_model'] == native['actual_model'] == 'gpt-6.1-sol'
    assert [row['mode'] for row in matrix['cases']] == ['request_approval', 'auto_approve', 'full_access']
    assert [row['native_approval_callbacks'] for row in matrix['cases']] == [1, 0, 0]
    assert all(row['actual_pi_tool_calls'] == row['codex_tool_intents_denied'] == 2
               and row['host_exited_after_owner_drop'] for row in matrix['cases'])
    assert matrix['written_files'] == 3 and matrix['revoke_before_confirmation_no_file']
    metadata = matrix['actual_codex_metadata']
    assert metadata['installed'] and metadata['readonly_query'] and metadata['execution_modes'] == []
    assert stop['actual_local_python_child'] and stop['tool_exited_before_callback_return']
    assert stop['pi_host_exited_before_owner_drop_return'] and stop['windows_handles_used_not_pid_absence']
    assert not stop['late_file_exists']
    assert len(native['checks']) == 4 and all(row['passed'] for row in native['checks']) and not native['errors']
    assert native['metrics']['process_handles_confirmed'] and native['metrics']['initial_cleanup_pending']
    assert any(row['AgentServer'] for row in native['metrics']['observed_processes'])
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert sha(ROOT / '.vscode/settings.json') == sha(ROOT / '.local/1116-editor-settings.original.json')
    rust('1116-policy-session-bound.log', 5)
    rust('1116-policy-broker-bound.log', 8)
    live = rust('1116-policy-real-adapters.log', 2)
    root = rust('1117-policy-root-regression.log', 33)
    host = rust('1117-policy-agent-regression.log', 3)
    assert 'Finished `dev` profile' in text_log('1116-policy-shared-clippy.log')
    assert 'Finished `dev` profile' in text_log('1116-policy-native-build.log')
    sources = [
        'crates/policy/src/session_permissions.rs', 'crates/policy/tests/session_permissions.rs',
        'crates/agent-host/Cargo.toml', 'crates/agent-host/src/lib.rs',
        'crates/agent-host/src/pi_process.rs', 'crates/agent-host/src/pi_permission_tests.rs',
        'crates/agent-host/tests/broker.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/imported_memory.rs', 'crates/app-runtime/src/desktop_root_selection.rs',
        'apps/windows/src/features/chat/ChatPane.tsx', 'workers/execution/codex_appserver.py',
        'evals/modules/POL/agent-control-native.cjs', 'evals/modules/POL/observe-processes.ps1',
        'specs/policy/backend-control-binding.md', 'Cargo.lock', 'tools/build/record-shared-execution.py',
    ]
    OUT.mkdir(parents=True)
    for file in ['adapter-matrix.json', 'actual-process-stop.json']:
        shutil.copyfile(ROOT / 'artifacts/policy' / file, OUT / file)
    for file in ['native.json', 'codex-execution-disabled.png', 'codex-readonly-answer.png',
                 'initial-question-unavailable.json', 'initial-process-observer-failure.json',
                 'native-script-before-observer-fix.cjs']:
        shutil.copyfile(ROOT / 'artifacts/policy/native' / file, OUT / file)
    logs = {
        '1116-policy-session-bound.log': 'policy-tests.log',
        '1116-policy-broker-bound.log': 'broker-tests.log',
        '1116-policy-real-adapters.log': 'actual-adapter-tests.log',
        '1117-policy-root-regression.log': 'root-regression.log',
        '1117-policy-agent-regression.log': 'host-regression.log',
        '1116-policy-shared-clippy.log': 'clippy.log',
        '1116-policy-consumer-typecheck.log': 'consumer-typecheck.log',
        '1116-policy-native-build.log': 'native-build.log',
        '1116-policy-codex-native-server-handles.log': 'native-checks.log',
        '1116-policy-codex-native.log': 'initial-terminal-state-failure.log',
        '1116-policy-codex-native-answer-state.log': 'initial-observer-failure.log',
        '1116-policy-root-regression.log': 'initial-root-mmap-failure.log',
        '1116-policy-root-regression-cache-off.log': 'second-root-allocation-failure.log',
    }
    for original, destination in logs.items():
        clean(original, OUT / destination)
    write(OUT / 'source-sha256.json', {path: sha(ROOT / path) for path in sources})
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'POL-006',
        'actual_model': 'gpt-6.1-sol', 'actual_pi_version': '1.5.2',
        'tested_codex_version': metadata['version'],
        'policy_contract_checks': 5, 'broker_contract_checks': 8,
        'actual_adapter_checks': 2, 'root_regression_checks': 33, 'host_regression_checks': 3,
        'unique_rust_checks_passed': 51, 'native_checks_passed': 4,
        'root_default_ignored': 7, 'host_default_ignored': 2,
        'host_ignored_explicitly_passed': 2, 'strict_clippy_passed': True,
        'actual_pi_read_and_create_calls': 6, 'actual_pi_files_read_back': 3,
        'approval_callbacks_by_mode': [1, 0, 0], 'codex_intents_rejected': 6,
        'positive_matrix_model_admissions': sum(row['model_admissions'] for row in matrix['cases']),
        'revoke_then_confirm_additional_files': 0, 'cancelled_tool_late_file': False,
        'codex_native_readonly_single_ms': native['metrics']['readonly_answer_ms'],
        'codex_cancel_to_observed_exit_single_ms': native['metrics']['cancel_to_all_observed_exit_ms'],
        'codex_initial_cleanup_pending': True, 'native_process_handles_verified': True,
        'native_binary_sha256': native['binary_sha256'],
        'actual_adapter_test_binary': executing_binary(live),
        'current_root_test_binary': executing_binary(root),
        'current_host_test_binary': executing_binary(host),
        'workspace_settings_restored_byte_for_byte': True, 'whole_mvp_complete': False,
        'limits': [
            'Actual Pi SDK/model with native-controlled grants, approval functions and fixed file/process tools; not a default GUI approval test.',
            'Codex tool-intent matrix uses its actual detected unsupported execution capability, not successful Codex native-tool execution.',
            'Default GUI verifies real installed Codex readonly answering, disabled execution, stale Pi rejection and actual host process exit.',
            'Positive matrix admissions exclude revocation/cancellation/native GUI and are not HTTP success counts or total cost.',
            'Python control whole-turn duration includes model time and is not cancellation latency.',
            '12031 ms readonly and 208 ms cancellation are single debug observations, not inference p95 or a release SLA.',
            'Three positive file copies were independently read during tests, then their temporary directory was removed.',
            'Native cases were run on 2026-11-16; recording and final ordinary regressions completed on 2026-11-17.',
            'Tests do not explicitly modify global Codex configuration; independent authentication refresh is not measured.',
            'Initial wrong terminal-state wait, transient probe observation and two Root OOM failures are preserved.',
            'Computer/browser/additional tools, other adapters and complete MVP remain in their own unfinished cards.',
        ],
    }
    write(OUT / 'metrics.json', metrics)
    print(json.dumps(metrics, ensure_ascii=False))


if __name__ == '__main__':
    main()
