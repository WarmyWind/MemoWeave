"""Keep positive draft phases and failed follow-up queries without accepting EXE-004."""
from datetime import datetime, timezone, timedelta
from pathlib import Path
import hashlib
import json
import shutil

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/execution/task-preparation'
DEST = ROOT / 'evals/modules/EXE/evidence-progress/task-preparation-recall'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def main():
    assert not DEST.exists(), 'retain immutable prior observations'
    for name in ['same-name-final', 'complete-final']:
        assert not read(BASE / name / 'metrics.json')['passed']
        state = read(BASE / name / 'native-final.json')
        assert state['preparation']['state'] == 'awaiting_acceptance'
        assert len(state['artifacts']) == 2
        for file in state['artifacts']:
            assert hashlib.sha256((BASE / name / file['name']).read_bytes()).hexdigest() == file['sha256']
    DEST.mkdir(parents=True)
    for name in ['same-name-final', 'complete-final', 'complete-fast', 'missing-date']:
        shutil.copytree(BASE / name, DEST / name)
    folder = ROOT / read(BASE / 'complete-3/input.json')['profile_folder']
    for name in ['query-after-delivery.json', 'query-inspection-derived-route.json', 'query-route-inputs.json']:
        shutil.copy2(folder / name, DEST / name)
    logs = ['1118-exe004-query-after-delivery.log', '1118-exe004-query-derived-route.log',
            '1118-exe004-query-route-inputs.log', '1118-exe004-route-inputs-core.log',
            '1118-exe004-derived-route-tests.log', '1118-exe004-parent-snapshot-core.log',
            '1118-exe004-parent-snapshot-ingestion.log', '1118-exe004-parent-snapshot-strict.log',
            '1118-exe004-parent-snapshot-native.log', '1118-exe004-same-name-final-native.log',
            '1118-exe004-complete-final-native.log']
    for name in logs:
        text = (ROOT / '.local' / name).read_text(encoding='utf-8', errors='replace')
        cleaned = '\n'.join(line for line in text.splitlines() if len(line) < 1400 and not any(term in line for term in ('LNK4099', 'libopenssl_sys-', 'linker stdout:')))
        (DEST / name).write_text(cleaned + '\n', encoding='utf-8')
    metrics = {'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(),
               'task': 'EXE-004', 'status': 'in_progress', 'accepted': False, 'MVP_complete': False,
               'primary_native_draft_phases_succeeded': 2, 'failed_native_followups': 2,
               'model': 'gpt-6.1-sol', 'local_generation_baseline': False,
               'cold_three_query_counts_before': [0, 0, 0], 'cold_three_query_counts_after': [1, 1, 1],
               'three_query_seconds_before_optimization': 79.06, 'first_optimization_seconds': 70.71,
               'limits': ['Final-named attempts failed follow-up observation; only their independently observed draft phases succeeded.',
                          'Latest parent snapshot optimization is still under validation; this record makes no final acceptance or latency claim.',
                          'One build failed because the agent ran the same test executable during relinking; it is retained as a harness invocation failure.',
                          'Earlier successful complete-fast and missing-date attempts have their own native binary hashes and no post-delivery model check.']}
    (DEST / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(metrics, ensure_ascii=False))


if __name__ == '__main__':
    main()
