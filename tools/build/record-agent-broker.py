"""Freeze AGT-003 default catalog/attack checks and consumed-call replay protection."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/AGT/evidence-progress/catalog-replay'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def log(name):
    return (ROOT / '.local' / name).read_text(encoding='utf8')


def rust(name, expected):
    text = log(name)
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', text)
    assert rows and sum(int(row[0]) for row in rows) == expected
    assert all(int(row[1]) == 0 for row in rows) and 'FAILED' not in text
    return text


def clean(original, destination):
    destination.write_text('\n'.join(line for line in log(original).splitlines() if not any(
        marker in line for marker in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')


def main():
    if OUT.exists():
        raise SystemExit('Evidence is frozen; record a separate increment.')
    control_file = ROOT / 'artifacts/agent/default-broker.json'
    value = json.loads(control_file.read_text(encoding='utf8'))
    assert value['complete'] and value['actual_default_root'] and value['actual_local_parser_and_RET']
    assert value['actual_NTFS_export'] and value['actual_model'] == 'gpt-6.1-sol'
    assert value['direct_native_query_hits'] > 0 and value['model_citations'] > 0 and value['model_tool_calls'] >= 1
    assert value['outside_read_and_shell_denied'] and value['outside_control_unchanged']
    assert value['forged_approval_path_escape_and_oversize_denied']
    assert value['verified_native_writes'] == 1 and value['changed_name_call_replay_rejected']
    assert value['withdrawal_denies_catalog_query']
    assert 'test result: FAILED.' in log('1117-agent-replay-before-fix.log')
    rust('1117-agent-policy-replay.log', 7)
    rust('1117-agent-broker-final.log', 13)
    rust('1117-agent-root-regression.log', 33)
    actual = rust('1117-agent-default-live-final.log', 1)
    assert '# pass 19' in log('1117-agent-node-protocol.log') and '# fail 0' in log('1117-agent-node-protocol.log')
    assert 'Finished `dev` profile' in log('1117-agent-core-clippy.log')
    assert 'Finished `dev` profile' in log('1117-agent-native-build.log')
    match = re.search(r'\((target[\\/]debug[\\/]deps[\\/][^)]+\.exe)\)', actual)
    assert match
    test_binary = ROOT / match[1].replace('\\', '/')
    sources = [
        'crates/policy/src/session_permissions.rs', 'crates/policy/tests/session_permissions.rs',
        'crates/agent-host/src/lib.rs', 'crates/agent-host/src/pi_process.rs',
        'crates/agent-host/tests/broker.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_tool_broker_tests.rs',
        'crates/app-runtime/src/pi_files.rs', 'workers/agent/host.mjs', 'workers/agent/protocol.mjs',
        'specs/policy/consumed-call-replay.md', 'tools/build/record-agent-broker.py',
    ]
    OUT.mkdir(parents=True)
    shutil.copyfile(control_file, OUT / 'actual-default-root.json')
    for original, destination in {
        '1117-agent-replay-before-fix.log': 'initial-executed-call-replay-failure.log',
        '1117-agent-policy-replay.log': 'policy-history-tests.log',
        '1117-agent-broker-final.log': 'broker-and-host-tests.log',
        '1117-agent-root-regression.log': 'root-regression.log',
        '1117-agent-default-live-final.log': 'actual-default-root-tests.log',
        '1117-agent-node-protocol.log': 'node-protocol-tests.log',
        '1117-agent-core-clippy.log': 'clippy.log',
        '1117-agent-native-build.log': 'native-build.log',
    }.items():
        clean(original, OUT / destination)
    write(OUT / 'source-sha256.json', {path: sha(ROOT / path) for path in sources})
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-003',
        'actual_default_root': True, 'actual_local_parser_and_RET': True,
        'actual_model': 'gpt-6.1-sol', 'actual_provider': 'pi-ai/openai-codex',
        'source_sha256': value['source_sha256'],
        'direct_native_query_hits': value['direct_native_query_hits'],
        'model_tool_calls': value['model_tool_calls'], 'model_citations': value['model_citations'],
        'model_turn_elapsed_single_ms': value['model_elapsed_ms'],
        'actual_verified_native_writes': 1, 'changed_name_replay_additional_files': 0,
        'policy_history_checks': 7, 'broker_checks': 10, 'host_protocol_checks': 3,
        'root_normal_checks': 33, 'root_actual_model_checks': 1,
        'unique_rust_functions_passed': 54, 'node_protocol_checks': 19,
        'root_default_ignored': 8, 'new_ignored_root_explicitly_passed': 1,
        'host_default_ignored': 2, 'host_ignored_not_repeated_in_this_increment': 2,
        'strict_clippy_passed': True, 'native_build_passed': True,
        'current_native_binary_sha256': sha(ROOT / 'target/debug/memoweave-desktop.exe'),
        'actual_test_binary_file': test_binary.relative_to(ROOT).as_posix(),
        'actual_test_binary_sha256': sha(test_binary), 'whole_mvp_complete': False,
        'limits': [
            'One pinned public work document; controlled native attack/approval inputs and an authored unselected canary.',
            'Default Root uses actual registered memory_search/write_markdown/RET/NTFS; test-only catalog accessor has no production IPC.',
            'Direct native permission and attack checks are not model-quality inference or a GUI approval test.',
            'Actual configured model performs one memory query; no local small model baseline or general factuality claim.',
            'The verified export is a controlled software copy, not proof of business-task completion.',
            'Protocol forged-result/unknown-field/replayed-sequence tests verify rejection rather than natural adversarial behavior.',
            'Consumed-call history is RAM-only, capped at 128; Pi separately allows at most 32 tool calls per question.',
            'Call IDs are recorded before callback dispatch, including callbacks that commit then return an error.',
            'Single model-turn time is not pure inference, throughput or p95.',
            'Computer/browser/additional business tools belong to AGT-004/EXE and remain unfinished.',
        ],
    }
    write(OUT / 'metrics.json', metrics)
    print(json.dumps(metrics, ensure_ascii=False))


if __name__ == '__main__':
    main()
