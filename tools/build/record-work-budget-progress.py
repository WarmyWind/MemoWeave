"""Freeze the verified budget fix while the remaining full-card work continues."""
from pathlib import Path
import hashlib
import json
import re
import shutil
import uuid
from datetime import datetime

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/AGT/evidence-progress/work-budget'


def read(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def write(p, value):
    p.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main():
    assert not FINAL.exists(), 'Do not overwrite frozen evidence.'
    artifacts = ROOT / 'artifacts/agent/work-validation'
    native = read(artifacts / 'native.json')
    group = native['groups'][0]
    assert group['id'] == 'settings-design' and group['passed']
    assert len(group['inputs']) == 3 and group['draft']['turn']['state'] == 'completed'
    assert group['draft']['UI_settled_ms'] > 120000 and group['draft']['file_absent_before_approval']
    assert group['boot']['binary_sha256'] == sha(ROOT / group['boot']['binary_file']) == sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert len(group['draft']['turn']['citations']) > 0
    failure = read(ROOT / '.local/1117-work-initial-fixed-budget/native.json')
    assert failure['failed_native_snapshot']['turns'][-1]['failure'] == 'timed_out'
    assert not failure['failed_native_snapshot']['artifacts']
    cancel = read(artifacts / 'actual-three-stage-cancel.json')
    assert cancel['actual_default_Root'] and cancel['actual_model'] == 'gpt-6.1-sol'
    assert len(cancel['cases']) == 3 and all(c['committed_or_pending_files'] == 0 and c['owned_process_objects_exited'] for c in cancel['cases'])
    stage = ROOT / '.local' / ('work-budget-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    write(stage / 'actual-first-work-group.json', group)
    write(stage / 'actual-three-stage-cancel.json', cancel)
    write(stage / 'initial-fixed-budget-failure.json', failure)
    for name in ['settings-design-review.md', 'settings-design-draft.png', 'settings-design-gap.png', 'settings-design-resources.summary.json', 'fixtures.json']:
        shutil.copyfile(artifacts / name, stage / name)
    for name in ['failure.png', 'settings-design-resources.summary.json']:
        shutil.copyfile(ROOT / '.local/1117-work-initial-fixed-budget' / name, stage / ('initial-' + name))

    def log(source, target):
        data = (ROOT / '.local' / source).read_text(encoding='utf8', errors='replace')
        (stage / target).write_text('\n'.join(l for l in data.splitlines() if len(l) < 2000 and not any(k in l for k in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return data

    tests = []
    for source, target in [('1117-work-budget-root-tests-2.log', 'root-tests.log'), ('1117-work-budget-agent-tests.log', 'agent-tests.log'), ('1117-work-consumers.log', 'consumer-tests.log')]:
        tests += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(source, target))
    assert sum(int(n) for n, _ in tests) == 62 and sum(int(n) for _, n in tests) == 30
    node = log('1117-work-budget-node-final.log', 'node-tests.log')
    assert '# pass 21' in node and '# fail 0' in node
    assert '1 passed; 0 failed' in log('1117-work-three-stage-cancel-budget.log', 'actual-three-stage-cancel.log')
    assert 'Finished `dev` profile' in log('1117-work-clippy-final.log', 'clippy.log')
    assert 'Finished `dev` profile' in log('1117-work-budget-native-build.log', 'native-build.log')
    assert not log('1117-work-types.log', 'typescript.log').strip()
    assert 'built in' in log('1117-work-vite.log', 'vite.log')
    for name in ['boundaries', 'schemas', 'plan-progress']:
        log('1117-work-' + name + '.log', name + '.log')
    for name in ['1117-work-three-stage-cancel.log', '1117-work-budget-root-tests.log', '1117-work-clippy.log']:
        log(name, 'initial-' + name)
    sources = ['crates/agent-host/src/pi_process.rs', 'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/imported_memory.rs',
               'crates/app-runtime/src/pi_files.rs', 'crates/app-runtime/src/pi_progress.rs', 'crates/app-runtime/src/pi_test_barriers.rs',
               'crates/app-runtime/src/desktop_work_cancel_tests.rs', 'crates/desktop-api/src/lib.rs', 'apps/windows/src/bridge.ts',
               'apps/windows/src/features/chat/BuiltinProgress.tsx', 'workers/agent/host.mjs', 'workers/agent/protocol.mjs',
               'workers/agent/test/protocol.test.mjs', 'workers/agent/test/model-admission.test.mjs', 'specs/models/pi-runtime.json',
               'specs/agent/stdio-v1.md', 'evals/modules/AGT/prepare-work-fixtures.py', 'evals/modules/AGT/work-validation-native.cjs',
               'evals/modules/UIW/native-session-harness.cjs', 'tools/build/sample-owned-process-tree.py', 'tools/build/record-work-budget-progress.py']
    write(stage / 'source-sha256.json', {p: sha(ROOT / p) for p in sources})
    write(stage / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-006', 'card_status': 'in_progress',
        'accepted_cards': [], 'ordinary_unique_Rust_passed': 62, 'ordinary_Node_passed': 21,
        'ordinary_ignored_Rust': 30, 'explicit_actual_Root_functions_passed': 1, 'ignored_not_run_in_this_increment': 29,
        'actual_cancel_phases': 3, 'actual_public_work_groups_completed': 1, 'required_work_groups': 3,
        'work_observed_UI_settled_ms': group['draft']['UI_settled_ms'], 'native_approval_wait_ms': group['draft']['approval_wait_ms'],
        'work_tool_calls': group['draft']['turn']['tool_calls'], 'model': 'gpt-6.1-sol', 'provider': 'pi-ai/openai-codex',
        'binary_sha256': group['boot']['binary_sha256'], 'visual_and_draft_review_before_freeze': True,
        'remaining_actor_is_still_running': True, 'ten_task_performance_not_yet_accepted': True,
        'limits': ['This is a verified incremental fix, not AGT-006 or full MVP acceptance.',
                   'The same genuine original document and two images that failed the former fixed budget now produce a traceable draft after real approval. The observed 291-second workflow includes model/API/tool/IPC/UI work, not pure inference or a percentile.',
                   'Three cancellation phases use controlled test-only barriers after real native work. Their timings include deliberate controls and are not natural latency.',
                   'Two further public workgroups, ten-task fixed-denominator performance, independent original/draft reopening and final process cleanup still require completion.'],
        'MVP_complete': False,
    })
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'accepted_cards': [], 'MVP_complete': False}))


if __name__ == '__main__':
    main()
