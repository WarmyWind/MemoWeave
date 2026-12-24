"""Freeze completed actual AGT work, cancellation, recovery and performance evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid
import psutil
import argparse

ROOT = Path(__file__).resolve().parents[2]
ART = ROOT / 'artifacts/agent/work-validation'
FINAL = ROOT / 'evals/modules/AGT/evidence/work-validation'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def main(observations_only=False):
    final = ROOT / 'evals/modules/AGT/evidence-progress/work-observations' if observations_only else FINAL
    accepted = [] if observations_only else ['AGT-006']
    assert not final.exists(), 'Never overwrite frozen evidence.'
    native = read(ART / 'native.json')
    assert not native['errors'] and native['all_requested_runs_terminal']
    assert native['model'] == 'gpt-6.1-sol' and native['provider'] == 'pi-ai/openai-codex'
    assert len(native['groups']) == 3 and all(g['passed'] for g in native['groups'])
    perf = read(ART / 'performance-summary.json')
    assert native['performance']['finished'] and len(native['performance']['attempts']) == perf['denominator'] == 10
    assert perf['successes'] + perf['failures'] == 10
    assert observations_only or perf['failures'] == 0, 'Observed failures need root-cause investigation and a current fixed-denominator regression before whole-card acceptance; retain all earlier failed runs.'
    reopen = read(ART / 'actual-work-originals-reopen.json')
    assert reopen['actual_default_Root_reopen'] and reopen['actual_model_or_parser_calls'] == 0
    assert len(reopen['groups']) == 3 and sum(len(g['verified_originals']) for g in reopen['groups']) == 7
    cancel = read(ART / 'actual-three-stage-cancel.json')
    assert len(cancel['cases']) == 3 and cancel['owned_node_census_after'] == 0
    assert all(c['owned_process_objects_exited'] and c['committed_or_pending_files'] == 0 for c in cancel['cases'])
    review = read(ART / 'manual-review.json')
    expected = [g['id'] + '-draft.png' for g in native['groups']] + ['performance-final.png']
    expected += ['settings-design-review.md', 'display-design-review.md', 'maintenance-draft.md']
    assert set(review['reviewed_files']) == set(expected)
    assert all(review['reviewed_files'][name]['sha256'] == sha(ART / name) for name in expected)
    binary = sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert native['performance']['boot']['binary_sha256'] == binary
    assert all(g['boot']['binary_sha256'] == binary == sha(ROOT / g['boot']['binary_file']) for g in native['groups'])
    fixtures = read(ART / 'fixtures.json')
    for group in fixtures['groups']:
        actual = next(g for g in native['groups'] if g['id'] == group['id'])
        assert actual['draft']['file_absent_before_approval']
        assert actual['draft']['turn']['state'] == 'completed'
        body = (ART / group['output']).read_text(encoding='utf8')
        assert sha(ART / group['output']) == actual['draft']['artifact']['sha256']
        assert all(term in body for term in group['required_terms'] + group['required_gaps'])
        assert all(any(i['name'] in c['label'] for c in actual['draft']['turn']['citations']) for i in group['inputs'])

    # Check real sampled process identities, including creation time to reject PID reuse.
    identities = set()
    for path in list(ART.glob('*-resources.jsonl')) + list((ART / 'initial-observer-failure').glob('*-resources.jsonl')):
        for line in path.read_text(encoding='utf8').splitlines():
            for proc in json.loads(line).get('observed_processes', []):
                identities.add((proc['pid'], proc['created_seconds']))
    live = []
    for pid, created in identities:
        try:
            proc = psutil.Process(pid)
            if abs(proc.create_time() - created) < .001 and proc.is_running():
                live.append({'pid': pid, 'created_seconds': created, 'name': proc.name()})
        except psutil.NoSuchProcess:
            pass
    assert not live, f'Owned sampled processes still live: {live}'
    script_names = {'work-validation-native.cjs', 'work-performance-native.cjs'}
    actor_census = []
    for proc in psutil.process_iter(['pid', 'name', 'cmdline']):
        try:
            argv = proc.info['cmdline'] or []
            if proc.info['name'].lower() == 'node.exe' and any(Path(a).name in script_names for a in argv[1:3]):
                actor_census.append(proc.pid)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    assert not actor_census, 'Freeze only after authoritative native actors exit.'
    stage = ROOT / '.local' / ('work-final-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    for path in ART.iterdir():
        if path.is_file() and path.suffix in {'.json', '.jsonl', '.png', '.md', '.yaml'}:
            shutil.copyfile(path, stage / path.name)
    shutil.copytree(ART / 'initial-observer-failure', stage / 'initial-observer-failure')
    # The first failed functional run is separately retained; it is not task 11.
    failed_budget = ROOT / '.local/1117-work-initial-fixed-budget'
    (stage / 'initial-fixed-budget').mkdir()
    for name in ['native.json', 'failure.png', 'settings-design-gap.png', 'settings-design-resources.summary.json', 'settings-design-resources.jsonl', 'fixtures.json']:
        shutil.copyfile(failed_budget / name, stage / 'initial-fixed-budget' / name)
    originals = stage / 'originals'
    originals.mkdir()
    for group in fixtures['groups']:
        for source in group['inputs']:
            path = ROOT / source['path']
            assert sha(path) == source['sha256']
            target = originals / source['name']
            if target.exists():
                assert sha(target) == source['sha256']
            else:
                shutil.copyfile(path, target)

    def log(name, target=None):
        raw = (ROOT / '.local' / name).read_bytes()
        data = raw.decode('utf16' if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else 'utf-8-sig', errors='replace')
        (stage / (target or name)).write_text('\n'.join(line for line in data.splitlines()
            if len(line) < 2000 and not any(term in line for term in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
        return data

    results = []
    for name in ['1117-work-budget-root-tests-2.log', '1117-work-budget-agent-tests.log', '1117-work-consumers.log']:
        results += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(name))
    assert sum(int(n) for n, _ in results) == 62 and sum(int(n) for _, n in results) == 30
    node = log('1117-work-budget-node-final.log')
    assert '# pass 21' in node and '# fail 0' in node
    for name in ['1117-work-three-stage-cancel-budget.log', '1117-work-originals-reopen.log']:
        assert '1 passed; 0 failed' in log(name)
    for name in ['1117-work-clippy-final.log', '1117-work-budget-native-build.log']:
        assert 'Finished `dev` profile' in log(name)
    assert not log('1117-work-types.log').strip()
    assert 'built in' in log('1117-work-vite.log')
    for name in ['1117-work-native-budget.log', '1117-work-performance-observer-fixed.log',
                 '1117-work-three-stage-cancel.log', '1117-work-budget-root-tests.log', '1117-work-clippy.log',
                 '1117-work-boundaries.log', '1117-work-schemas.log', '1117-work-plan-progress.log']:
        log(name)
    source_pins = read(ROOT / 'evals/modules/AGT/evidence-progress/work-budget/source-sha256.json')
    for name in ['evals/modules/AGT/work-performance-native.cjs', 'evals/modules/AGT/summarize-work-performance.py',
                 'tools/build/record-work-validation.py', 'specs/agent/work-validation.md']:
        source_pins[name] = ''
    write(stage / 'source-sha256.json', {name: sha(ROOT / name) for name in source_pins})
    write(stage / 'process-census.json', {'sampled_unique_process_identities': len(identities), 'still_live_matching_identities': live,
        'owned_actor_nodes': actor_census, 'PID_creation_time_checked': True, 'unrelated_user_processes_stopped': False})
    write(stage / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-006', 'accepted_cards': accepted,
        'card_status': 'in_progress' if observations_only else 'done',
        'verification_matrix': {'V1_public_work_groups': 3, 'V1_traceable_inputs': 7,
            'V2_actual_cancellation_phases': 3, 'V3_fixed_task_denominator': 10},
        'model': native['model'], 'provider': native['provider'], 'binary_sha256': binary,
        'ordinary_unique_Rust_passed': 62, 'ordinary_Node_passed': 21, 'ordinary_ignored_Rust': 30,
        'explicit_actual_Root_functions_passed': 2, 'ignored_not_run_in_this_increment': 28,
        'performance_successes': perf['successes'], 'performance_failures': perf['failures'],
        'performance': 'performance-summary.json', 'prior_performance_observation': native['prior_performance_observation'],
        'initial_work_and_observer_run_source_commit': '3a6bd3c',
        'visual_and_full_draft_review_before_freeze': True, 'owned_process_census_zero': True,
        'limits': [
            'Observed main-model failures still require investigation; this freezes observations only, not whole-card or MVP acceptance.' if observations_only else 'This accepts AGT-006 only; the full MVP still has outstanding task cards.',
            'Three small fixed public-work fixtures are genuine source bytes, not user business completion or broad task success-rate evidence. Source occurrence times are unknown; mtimes are explicit simulation.',
            'Work and task timings include actual configured-model APIs, preflight, tools and UI; no pure inference or remote GPU cold-load measurement is claimed.',
            'Cancellation phases use test-only controls after real native retrieval/file writes. They are not natural-latency samples.',
            'Both the earlier fixed-budget functional failure and the failed observer performance declaration are retained. The final ten-task run has its own declared denominator and does not replace earlier failures.',
            'The performance card records successes and failures rather than asserting a production latency SLA. Detailed RSS, first-process versus actual reuse, failure states and measurement limits are in performance-summary.json.'
        ], 'MVP_complete': False,
    })
    final.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(final)
    print(json.dumps({'frozen': final.relative_to(ROOT).as_posix(), 'accepted_cards': accepted, 'MVP_complete': False}))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--observations-only', action='store_true', help='Preserve complete observations without accepting the card, including unresolved native failures.')
    main(parser.parse_args().observations_only)
