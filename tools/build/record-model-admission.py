"""Freeze per-request Core admission and genuine configured-model UI evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/AGT/evidence-progress/model-admission'


def sha(path):
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1 << 20), b''):
            digest.update(block)
    return digest.hexdigest()


def main():
    if OUT.exists():
        raise SystemExit('Frozen increment exists; record further changes separately.')
    primary = json.loads((ROOT / 'artifacts/desktop/model-admission-native.json').read_text(encoding='utf8'))
    cold = json.loads((ROOT / 'artifacts/desktop/model-admission-cold.json').read_text(encoding='utf8'))
    assert len(primary['checks']) == 11 and len(cold['checks']) == 8
    assert all(item['passed'] for item in primary['checks'] + cold['checks'])
    assert not primary['errors'] and not cold['errors']
    assert primary['actual_model'] == cold['actual_model'] == 'gpt-6.1-sol'
    binary = (ROOT / primary['binary_file']).resolve()
    assert binary.is_relative_to((ROOT / '.local').resolve())
    assert primary['binary_sha256'] == cold['binary_sha256'] == sha(binary)
    rust = (ROOT / '.local/1115-model-admission-rust.log').read_text(encoding='utf8')
    results = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;', rust)
    assert sorted(int(passed) for passed, _, _ in results) == [3, 28]
    assert all(failed == ignored == '0' for _, failed, ignored in results)
    node = (ROOT / '.local/1115-model-admission-node.log').read_text(encoding='utf8')
    assert '# pass 19' in node and '# fail 0' in node
    for name in ['clippy', 'native-build']:
        log = (ROOT / f'.local/1115-model-admission-{name}.log').read_text(encoding='utf8')
        assert 'Finished `dev` profile' in log and 'error:' not in log
    artifact = cold['metrics']['approved_artifact']
    file = binary.parent / 'profile/exports' / artifact['name']
    assert file.resolve().is_relative_to((binary.parent / 'profile/exports').resolve())
    assert file.read_bytes() == b'Explicit approved GPT-6.1 Sol validation.'
    assert sha(file) == artifact['sha256']
    OUT.mkdir(parents=True)
    copies = {
        'artifacts/desktop/model-admission-native.json': 'native.json',
        'artifacts/desktop/model-admission-cold.json': 'cold.json',
        'artifacts/desktop/model-admission-settings.png': 'settings.png',
        'artifacts/desktop/model-admission-selected.png': 'selected.png',
        'artifacts/desktop/model-admission-cold.png': 'cold.png',
        'artifacts/desktop/model-admission-expired.png': 'expired.png',
        'artifacts/desktop/model-admission-approved-file.png': 'approved-file.png',
    }
    for source, destination in copies.items():
        shutil.copyfile(ROOT / source, OUT / destination)
    shutil.copyfile(file, OUT / 'approved-fixture.md')
    logs = {
        'node': 'node-tests.log', 'rust': 'rust-tests.log',
        'native': 'native-tests.log', 'cold': 'cold-tests.log',
        'clippy': 'clippy.log', 'native-build': 'native-build.log',
    }
    for source, destination in logs.items():
        raw = (ROOT / f'.local/1115-model-admission-{source}.log').read_text(encoding='utf8')
        clean = '\n'.join(line for line in raw.splitlines() if not any(word in line for word in ['LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'])) + '\n'
        (OUT / destination).write_text(clean, encoding='utf8')
    files = [
        'crates/agent-host/src/pi_process.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/pi_versions_tests.rs', 'workers/agent/model-routing.mjs',
        'workers/agent/protocol.mjs', 'workers/agent/host.mjs',
        'workers/agent/test/host.test.mjs', 'workers/agent/test/model-admission.test.mjs',
        'evals/modules/UIW/model-admission-native.cjs', 'evals/modules/UIW/model-admission-cold.cjs',
        'specs/models/pi-runtime.json', 'specs/agent/stdio-v1.md',
        'tools/build/record-model-admission.py',
    ]
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(),
        'actual_agent': 'builtin_pi', 'provider': 'openai-codex', 'model': 'gpt-6.1-sol',
        'real_authentication_tested': True, 'primary_native_checks': 11,
        'cold_fault_and_file_checks': 8, 'node_protocol_tests': 19,
        'rust_agent_host_tests': 3, 'rust_root_tests': 28,
        'failed_or_ignored_tests': 0, 'strict_clippy_passed': True,
        'binary_sha256': primary['binary_sha256'],
        'core_model_permit_required_before_each_http_request': True,
        'max_model_requests_per_run': 8, 'max_request_body_bytes': 1048576,
        'permit_wait_limit_seconds': 5,
        'pending_snapshot_p95_ms': primary['metrics']['pending_snapshot_p95_ms'],
        'status_during_choice_p95_ms': primary['metrics']['status_during_choice_p95_ms'],
        'samples_each': 30, 'selected_resume_single_ms': primary['metrics']['selected_resume_ms'],
        'cancel_single_ms': primary['metrics']['cancel_ms'],
        'expiry_single_ms': primary['metrics']['expiry_ms'],
        'approved_file_readback_sha256': artifact['sha256'],
        'approved_file_screenshot_waits_for_completed_dom': True,
        'credentials_copied_to_profile': False, 'real_codex_login_file_modified': False,
        'fallback_to_local_model': False, 'whole_MVP_complete': False,
        'limits': [
            'Authored small corpus; no general factuality or remote latency SLA claim.',
            'HTTP negative fixtures test SDK/protocol behavior, not model answer quality.',
            'No successful paid Anthropic account inference claimed.',
            'Current Codex login is reused; expired login must be renewed in Codex.',
            'Request bytes are not token counts or monetary estimates.',
            'Admission rechecks before dispatch; data already sent cannot be recalled.',
        ],
    }
    (OUT / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
