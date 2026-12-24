"""One-use freeze for reviewed instruction packages and actual configured Sol."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/AGT/evidence/skills'


def read(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def write(p, value):
    p.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main():
    assert not FINAL.exists(), 'Do not replace frozen evidence.'
    native_dir = ROOT / 'artifacts/uiw/agent-skills'
    native = read(native_dir / 'native.json')
    assert len(native['checks']) == 7 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['actual_default_Root'] and native['model'] == 'gpt-6.1-sol' and native['provider'] == 'pi-ai/openai-codex'
    assert native['binary_sha256'] == sha(ROOT / native['binary_file']) == sha(ROOT / 'target/debug/memoweave-desktop.exe')
    m = native['metrics']
    expected = {'memory-review': '工作记忆核对', 'document-check': '会话资料核对', 'file-draft': '文件初稿', 'work-brief': '工作说明与初稿', 'browser-check': '浏览器与窗口核对'}
    assert {case['name'] for case in m['cases']} == set(expected)
    for case in m['cases']:
        turn = case['turn']
        assert turn['state'] == 'completed'
        assert any(s['tool'] == 'read_agent_skill' and s['state'] == 'completed' and s['method'] == expected[case['name']] for s in turn['steps'])
        if case['name'] in ['memory-review', 'document-check', 'work-brief']:
            assert turn['citations']
    assert len(m['approvals']) == 2 and all(a['file_absent_before_native_approval'] for a in m['approvals'])
    assert m['global_skills_before'] == m['global_skills_after']
    assert m['cold_reopen_turn']['state'] == 'completed' and m['cold_reopen_turn']['tool_calls'] == 0
    package = read(ROOT / 'resources/agent-skills/bundle.json')
    assert len(package['skills']) == 5
    assert m['installed']['sha256'] == sha(ROOT / 'resources/agent-skills/bundle.json')
    profile = ROOT / native['folder'] / 'profile'
    active = read(profile / 'agent-skills/active.json')
    assert active == m['installed']
    assert sha(profile / 'agent-skills' / (active['sha256'] + '.json')) == active['sha256']
    for case in m['cases']:
        for artifact in case['artifacts']:
            assert sha(profile / 'exports' / artifact['name']) == artifact['sha256']
    for skill in package['skills']:
        assert skill['instructions_sha256'] == sha(ROOT / skill['source'].removeprefix('project:'))
    malicious = read(ROOT / 'artifacts/policy/skills-malicious.json')
    assert malicious['actual_model'] == 'gpt-6.1-sol' and malicious['actual_native_broker']
    assert malicious['native_approval_callbacks'] == 1 and malicious['actual_written_files'] == 0 and malicious['unknown_shell_denied']
    fixture = Path((ROOT / '.local/1117-question-scope-target.txt').read_text(encoding='utf-8-sig').strip())
    guard = read(fixture / 'read-only-guard.json')
    assert guard['full_access_still_denied_markdown_and_docx'] and guard['actual_memory_consent_revocation_cleared_old_answer_and_scope']
    assert guard['old_broker_denied_after_revocation'] and guard['exports_created'] == 0
    assert len(guard['warm_native_retrieval_ms']) == 20
    assert any(s['method'] == '工作记忆核对' for s in guard['actual_question_turn']['steps'])
    process = read(ROOT / '.local/1117-agent-skills-processes.json')
    assert process['matched_count'] == 0
    review = read(ROOT / '.local/1117-agent-skills-visual-review.json')
    assert len(review['reviewed_images']) == 6
    assert all(sha(ROOT / p) == digest for p, digest in review['reviewed_images'].items())
    stage = ROOT / '.local' / ('agent-skills-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    (stage / 'native').mkdir()
    for p in native_dir.iterdir():
        if p.suffix in ['.json', '.png', '.md'] and p.name != 'failure.png':
            shutil.copyfile(p, stage / 'native' / p.name)
    for name, value in [('actual-malicious-skill.json', malicious), ('actual-core-guard.json', guard), ('processes-after.json', process), ('visual-review.json', review)]:
        write(stage / name, value)
    shutil.copytree(ROOT / 'resources/agent-skills', stage / 'package')
    shutil.copyfile(ROOT / 'specs/agent/skill-research.json', stage / 'upstream-research.json')

    def log(source, target):
        text = (ROOT / '.local' / source).read_text(encoding='utf8', errors='replace')
        (stage / target).write_text('\n'.join(l for l in text.splitlines() if len(l) < 2000 and not any(k in l for k in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return text

    results = []
    for source, target in [('1117-agent-skills-agent-tests-final.log', 'agent-tests.log'), ('1117-agent-skills-root-tests.log', 'root-tests.log'), ('1117-agent-skills-consumers.log', 'consumer-tests.log')]:
        results += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(source, target))
    assert sum(int(n) for n, _ in results) == 61 and sum(int(n) for _, n in results) == 28
    for source, target in [('1117-agent-skills-malicious.log', 'actual-malicious-skill.log'), ('1117-agent-skills-core-guard.log', 'actual-core-guard.log')]:
        assert '1 passed; 0 failed' in log(source, target)
    node = log('1117-agent-skills-node-tests.log', 'node-tests.log')
    assert '# pass 19' in node and '# fail 0' in node
    assert log('1117-agent-skills-native-3.log', 'native-six-checks-and-cold-port-failure.log').count('PASS ') == 6
    assert log('1117-agent-skills-native-cold.log', 'native-cold-reopen.log').count('PASS ') == 1
    shutil.copyfile(ROOT / '.local/1117-agent-skills-six-executed.cjs', stage / 'executed-six-check-actor.cjs')
    assert 'Finished `dev` profile' in log('1117-agent-skills-clippy.log', 'clippy.log')
    assert 'Finished `dev` profile' in log('1117-agent-skills-native-build-final.log', 'native-build.log')
    assert not log('1117-agent-skills-types-final.log', 'typescript.log').strip()
    assert 'built in' in log('1117-agent-skills-vite-final.log', 'vite.log')
    for name in ['boundaries', 'schemas', 'plan-progress']:
        log('1117-agent-skills-' + name + '.log', name + '.log')
    for i, source in enumerate(['1117-agent-skills-provider.log', '1117-agent-skills-provider-2.log', '1117-agent-skills-provider-3.log'], 1):
        log(source, f'initial-provider-harness-{i}.log')
    for label, source in [('settings-toggle', '1117-agent-skills-initial-settings-toggle'), ('native-prefixed-filename', '1117-agent-skills-initial-native-leaf'), ('cold-port-TIME_WAIT', '1117-agent-skills-initial-cold-port')]:
        destination = stage / ('initial-' + label)
        destination.mkdir()
        for name in ['native.json', 'failure.png']:
            shutil.copyfile(ROOT / '.local' / source / name, destination / name)
    sources = [
        'crates/agent-host/src/skills.rs', 'crates/agent-host/src/lib.rs', 'crates/agent-host/src/pi_permission_tests.rs', 'crates/agent-host/tests/skills.rs',
        'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/pi_progress.rs', 'crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts', 'apps/windows/src/features/chat/BuiltinProgress.tsx',
        'workers/agent/host.mjs', 'specs/models/pi-runtime.json', 'specs/agent/skills.md', 'specs/agent/skill-research.json',
        'evals/modules/UIW/native-session-harness.cjs', 'evals/modules/UIW/agent-skills-native.cjs', 'tools/build/pack-agent-skills.py', 'tools/build/record-agent-skills.py',
    ]
    sources += [p.relative_to(ROOT).as_posix() for p in (ROOT / 'resources/agent-skills').rglob('*') if p.is_file()]
    write(stage / 'source-sha256.json', {p: sha(ROOT / p) for p in sources})
    write(stage / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-005', 'ordinary_unique_Rust_passed': 61,
        'ordinary_Node_passed': 19, 'ordinary_ignored_Rust': 28, 'actual_ignored_Rust_unique_passed': 2,
        'ignored_Rust_not_run_in_this_increment': 26, 'actual_native_GUI_checks': 7,
        'reviewed_builtin_skills': 5, 'native_model': 'gpt-6.1-sol', 'provider': 'pi-ai/openai-codex',
        'binary_sha256': native['binary_sha256'], 'visual_review_before_freeze': True, 'MVP_complete': False,
        'warm_small_fixture_native_retrieval_p50_ms': guard['warm_native_retrieval_p50_ms'],
        'warm_small_fixture_native_retrieval_p95_ms': guard['warm_native_retrieval_p95_ms'],
        'limits': [
            'Five original instruction-only skills adapt existing Core tools. Reviewed upstream content, scripts, CLI installers and user-global skill directories are not imported. The private bundle is UNLICENSED project material; each upstream license file and commit is separately pinned.',
            'Only the native reviewed digest set admits packages. The current product installs the bundled package into its own profile and exposes no arbitrary marketplace/network install UI or model install command. Adding a reviewed release requires updating the native release allowlist.',
            'Browser-check runs the real missing-selected-window path and reports the gap; this GUI actor does not certify successful browser control. Existing AGT-004 native control evidence covers its separate provider. Markdown drafts are software controls and a draft from a genuine public proposal, not completed business tasks.',
            'The adversarial skill text and native approval decision are explicit module test controls. The actual configured Sol, Pi process, broker and no-write effect are real; this is not natural-work quality. The actual default Root separately verifies read-only FullAccess and consent revocation.',
            'The 20 warm local broker retrieval calls use two public-derived documents and two controlled native corrections. They exclude IPC, cold start and model inference; they are not large-library, perception or model p95. Ten-task and three-workgroup audits remain AGT-006.',
            'Three initial provider harness failures were an omitted cancel callback, reversed cancellation semantics and nonmonotonic test time. GUI harness failures toggled settings closed and mistook a requested basename for the existing session-prefixed native output name. Six actual GUI checks then passed; immediate cold-reopen port binding hit Windows TIME_WAIT with owner PID 0 after owned processes exited. Only the cold check was resumed on port 19331 using the same profile and exact executable. Six plus one are seven distinct checks, not thirteen. Original failures and executed six-check script are retained.',
            'Global-directory before/after hashes cover existing .codex/skills, .agents/skills and .pi/agent/skills under the actor account, not all machine files. Runtime source and skill-resource pins match the final tested build; complete long-term device and lifecycle gates remain outstanding.'
        ]
    })
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'ordinary_Rust': 61, 'Node': 19, 'actual_Rust': 2, 'native_checks': 7, 'MVP_complete': False}))


if __name__ == '__main__':
    main()
