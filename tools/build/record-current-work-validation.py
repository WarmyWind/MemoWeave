"""Freeze the current real AGT-006 matrix, retaining all failed observations."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil
import uuid

import psutil

ROOT = Path(__file__).resolve().parents[2]
ART = ROOT / 'artifacts/agent/work-validation-resume-shared-admission-picker-2'
FINAL = ROOT / 'evals/modules/AGT/evidence/work-validation'
PROGRESS = ROOT / 'evals/modules/AGT/evidence-progress/admission-streaming'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main():
    assert not FINAL.exists(), 'Never overwrite frozen evidence.'
    native = read(ART / 'native.json')
    perf = read(ART / 'performance-summary.json')
    assert native['all_requested_runs_terminal'] and not native['errors']
    assert native['performance']['finished'] and native['performance']['declared_denominator'] == 10
    attempts = native['performance']['attempts']
    assert len(attempts) == perf['denominator'] == 10
    assert [a['index'] for a in attempts] == list(range(1, 11))
    assert perf['successes'] == 9 and perf['failures'] == 1
    assert native['model'] == 'gpt-6.1-sol' and native['provider'] == 'pi-ai/openai-codex'
    assert len(native['groups']) == 3 and all(g['passed'] for g in native['groups'])
    failure = read(ART / 'failure-review.json')
    assert failure['native_sha256'] == sha(ART / 'native.json')
    assert failure['failed_indices'] == [5] and not failure['exact_transport_cause_known']
    failed = attempts[4]
    assert not failed['success'] and failed['turn']['state'] == 'failed'
    assert failed['turn']['failure_detail'] == {'code': 'network', 'http_status': None}
    assert not failed['turn']['answer'] and not failed['turn']['steps']
    assert all(a['success'] for a in attempts[5:]) and not attempts[5]['process_reused']
    assert all(r['native_failure_detail'] == a['turn'].get('failure_detail') for r, a in zip(perf['attempts'], attempts))

    reopen = read(ART / 'actual-work-originals-reopen.json')
    assert reopen['actual_default_Root_reopen'] and reopen['actual_model_or_parser_calls'] == 0
    assert len(reopen['groups']) == 3 and sum(len(g['verified_originals']) for g in reopen['groups']) == 7
    assert all(g['pending_staged_files'] == 0 for g in reopen['groups'])
    cancel = read(PROGRESS / 'actual-three-stage-cancel.json')
    assert cancel['owned_node_census_after'] == 0 and len(cancel['cases']) == 3
    assert all(c['owned_process_objects_exited'] and c['committed_or_pending_files'] == 0
               and c['new_session_has_no_old_turns_documents_approvals_or_artifacts'] for c in cancel['cases'])
    review = read(ART / 'manual-review.json')
    expected = {g['id'] + '-draft.png' for g in native['groups']}
    expected.update(['performance-final.png', 'settings-design-review.md', 'display-design-review.md', 'maintenance-draft.md'])
    assert not review['remaining'] and set(review['reviewed_files']) == expected
    assert all(review['reviewed_files'][name]['sha256'] == sha(ART / name) for name in expected)
    binary = sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert native['performance']['boot']['binary_sha256'] == binary == '38e9944e6eebb2ccb3807df692b0a8c8fe32b17e25ddb111af55a7d5bbc39307'
    assert all(g['boot']['binary_sha256'] == binary == sha(ROOT / g['boot']['binary_file']) for g in native['groups'])
    fixtures = read(ART / 'fixtures.json')
    for group in fixtures['groups']:
        actual = next(g for g in native['groups'] if g['id'] == group['id'])
        assert actual['draft']['file_absent_before_approval'] and actual['draft']['turn']['state'] == 'completed'
        body = (ART / group['output']).read_text(encoding='utf8')
        assert sha(ART / group['output']) == actual['draft']['artifact']['sha256']
        assert all(term in body for term in group['required_terms'] + group['required_gaps'])
        assert all(any(i['name'] in c['label'] for c in actual['draft']['turn']['citations']) for i in group['inputs'])

    identities = set()
    for path in ART.glob('*-resources.jsonl'):
        for line in path.read_text(encoding='utf8').splitlines():
            identities.update((p['pid'], p['created_seconds']) for p in json.loads(line).get('observed_processes', []))
    live = []
    for pid, created in identities:
        try:
            proc = psutil.Process(pid)
            if abs(proc.create_time() - created) < .001 and proc.is_running():
                live.append({'pid': pid, 'created_seconds': created, 'name': proc.name()})
        except psutil.NoSuchProcess:
            pass
    actors = []
    for proc in psutil.process_iter(['pid', 'name', 'cmdline']):
        try:
            argv = proc.info['cmdline'] or []
            if (proc.info['name'] or '').lower() == 'node.exe' and any(
                Path(a).name in {'work-validation-native.cjs', 'work-performance-native.cjs'} for a in argv[1:3]
            ):
                actors.append(proc.pid)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    assert not live and not actors, (live, actors)
    stage = ROOT / '.local' / ('current-work-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    for path in ART.iterdir():
        if path.is_file() and path.suffix in {'.json', '.jsonl', '.png', '.md', '.yaml'}:
            shutil.copyfile(path, stage / path.name)
    shutil.copyfile(PROGRESS / 'actual-three-stage-cancel.json', stage / 'actual-three-stage-cancel.json')
    shutil.copyfile(PROGRESS / 'actual-four-turn-regression.json', stage / 'actual-four-turn-regression.json')
    shutil.copyfile(PROGRESS / 'actual-readonly-and-revocation.json', stage / 'actual-readonly-and-revocation.json')
    originals = stage / 'originals'
    originals.mkdir()
    for group in fixtures['groups']:
        for source in group['inputs']:
            original = ROOT / source['path']
            assert sha(original) == source['sha256']
            shutil.copyfile(original, originals / source['name'])

    def log(name):
        raw = (ROOT / '.local' / name).read_bytes()
        data = raw.decode('utf16' if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else 'utf-8-sig', errors='replace')
        (stage / name).write_text('\n'.join(line for line in data.splitlines()
            if len(line) < 2000 and not any(t in line for t in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return data

    totals = []
    for name in ['1117-pi-final-root-tests.log', '1117-pi-final-agent-tests.log', '1117-pi-final-consumers.log']:
        totals += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(name))
    assert sum(int(n) for n, _ in totals) == 65 and sum(int(n) for _, n in totals) == 32
    node = log('1117-pi-text-coalesced-node.log')
    assert '# pass 28' in node and '# fail 0' in node
    for name in ['1117-pi-all-polls-actual.log', '1117-pi-final-cancel.log',
                 '1117-pi-final-readonly-revocation.log', '1117-pi-current-originals-reopen.log']:
        assert '1 passed; 0 failed' in log(name)
    for name in ['1117-pi-final-clippy-2.log', '1117-pi-final-native-build-2.log']:
        assert 'Finished `dev` profile' in log(name)
    assert not log('1117-pi-final-types.log').strip()
    assert 'built in' in log('1117-pi-final-vite.log')
    for name in ['1117-pi-full-native-shared.log', '1117-pi-full-native-picker.log',
                 '1117-pi-full-native-picker-resume.log', '1117-pi-full-native-picker-resume-2.log',
                 '1117-pi-final-boundaries.log', '1117-pi-final-schemas.log', '1117-pi-final-plan.log']:
        log(name)

    history = []
    for key in ['prior_full_observation', 'prior_native_drag_failure', 'prior_work_attempt']:
        entry = native[key]
        assert sha(ROOT / entry['path']) == entry['sha256']
        history.append({'kind': key, 'path': entry['path'], 'sha256': entry['sha256']})
    # Keep complete failed raw runs, including the pre-model resume harness failure.
    for suffix in ['shared-admission', 'shared-admission-picker', 'resume-shared-admission-picker']:
        folder = ROOT / ('artifacts/agent/work-validation-' + suffix)
        shutil.copytree(folder, stage / ('prior-' + suffix))
    history.append({'kind': 'admission_and_streaming_diagnostics', 'path': PROGRESS.relative_to(ROOT).as_posix() + '/metrics.json',
                    'sha256': sha(PROGRESS / 'metrics.json')})
    write(stage / 'prior-evidence.json', history)
    sources = set(read(PROGRESS / 'source-sha256.json'))
    sources.update(['evals/modules/UIW/native-session-harness.cjs', 'evals/modules/UIW/native-document-picker.ps1',
                    'tools/build/record-current-work-validation.py', 'specs/agent/work-validation.md'])
    write(stage / 'source-sha256.json', {name: sha(ROOT / name) for name in sorted(sources)})
    write(stage / 'process-census.json', {'sampled_unique_process_identities': len(identities),
          'still_live_matching_identities': live, 'owned_actor_nodes': actors, 'PID_creation_time_checked': True,
          'unrelated_user_processes_stopped': False})
    write(stage / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-006', 'card_status': 'done',
        'accepted_cards': ['AGT-006'], 'verification_matrix': {'V1_public_work_groups': 3, 'V1_traceable_inputs': 7,
            'V2_actual_cancellation_phases': 3, 'V3_fixed_task_denominator': 10},
        'model': native['model'], 'provider': native['provider'], 'binary_sha256': binary,
        'ordinary_unique_Rust_passed': 65, 'ordinary_Node_passed': 28, 'ordinary_ignored_Rust': 32,
        'explicit_actual_Root_functions_passed': 4, 'ignored_not_run_as_current_regressions': 28,
        'performance_successes': 9, 'performance_failures': 1, 'performance': 'performance-summary.json',
        'visual_and_full_draft_review_before_freeze': True, 'owned_process_census_zero': True,
        'input_entry': 'actual_owned_system_file_dialog_with_unchecked_consent_then_explicit_adoption',
        'limits': [
            'Only AGT-006 is accepted. Full MVP and other task cards remain outstanding.',
            'V3 records successes and failures; it has no ten-success or production latency threshold. The classified transport failure and following recovery remain in the declared denominator. The precise external transport cause is unknown.',
            'Same-process latency grows materially with history and native validation. This measurement is not acceptance of a latency SLA or a pure model inference benchmark.',
            'The third workgroup was resumed after a retained transport failure; first two groups were reused without duplicate model work. No short performance attempt existed before the final ten-task declaration began.',
            'Mouse positioning failed in this environment. The actual native file-picker path completed; this does not revalidate physical mouse OLE dragging.',
            'Three small real public fixtures and simulated mtimes do not establish user business completion, large-corpus throughput, perception performance or natural remote GPU cold load.',
            'RSS sums shared pages across owned processes and has five partial process-access samples. Main Pi RSS uses exact main-process PID and creation time, excluding auxiliary short-lived Node processes.',
            'Cancellation uses test-only barriers after real native retrieval, approval and NTFS staging; no production permission or deadline was relaxed.',
            'Earlier native-admission, functional-budget, observer, mouse-input, connection and resume-harness failures remain immutable or copied with source hashes.'
        ], 'MVP_complete': False,
    })
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'accepted_cards': ['AGT-006'],
                      'performance_successes': 9, 'performance_failures': 1, 'MVP_complete': False}))


if __name__ == '__main__':
    main()
