"""Freeze native import timeline/detail/graph, genuine restarts and scale checks."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/ING/evidence-progress/import-activity'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    if OUT.exists():
        raise SystemExit('Frozen import activity increment exists; use a new directory.')
    native = json.loads((ROOT / 'artifacts/desktop/import-activity-native.json').read_text(encoding='utf8'))
    actual = json.loads((ROOT / 'artifacts/import/import-activity-root.json').read_text(encoding='utf8'))
    scale = json.loads((ROOT / 'artifacts/import/import-activity-scale.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 9 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['metrics']['actual_native_cold_restart']
    assert native['metrics']['cancelled_action_preserves_saved_sources']
    assert native['metrics']['overview']['center'] is None
    assert len(native['metrics']['overview']['nodes']) == 7
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert actual['actual_appcontainer_parser'] and actual['logical_import_actions'] == 1
    assert actual['all_sources_unavailable_hides_activity'] and actual['additional_ing_batch_writes'] == 0
    assert scale['authored_sources'] == 100 and scale['logical_import_actions'] == 1
    assert scale['recovered_after_twenty'] and scale['samples_each'] == 30 and scale['additional_ing_writes'] == 0
    regression = (ROOT / '.local/1116-import-activity-regression-overview.log').read_text(encoding='utf8')
    outcomes = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;', regression)
    assert len(outcomes) == 5 and sum(int(p) for p, _, _ in outcomes) == 60
    assert all(int(f) == 0 for _, f, _ in outcomes) and sum(int(i) for _, _, i in outcomes) == 10
    assert 'test result: ok. 2 passed; 0 failed; 0 ignored;' in (ROOT / '.local/1116-import-activity-root-overview.log').read_text(encoding='utf8')
    assert 'test result: ok. 1 passed; 0 failed; 0 ignored;' in (ROOT / '.local/1116-import-activity-scale.log').read_text(encoding='utf8')
    for path in ['.local/1116-import-activity-clippy-overview.log', '.local/1116-import-activity-native-overview-build.log', '.local/1116-import-activity-ui-build.log']:
        raw = (ROOT / path).read_text(encoding='utf8')
        assert ('Finished `dev` profile' in raw or 'built in' in raw) and 'error:' not in raw
    OUT.mkdir(parents=True)
    for source, destination in [
        ('artifacts/import/import-activity-root.json', 'root.json'),
        ('artifacts/import/import-activity-scale.json', 'scale.json'),
        ('artifacts/import/batch-cold-root.json', 'hundred-source-cold.json'),
        ('artifacts/desktop/import-activity-native.json', 'native.json'),
        ('artifacts/desktop/import-activity-timeline.png', 'timeline.png'),
        ('artifacts/desktop/import-activity-graph.png', 'graph.png'),
        ('artifacts/desktop/import-activity-overview.png', 'overview.png'),
        ('artifacts/desktop/import-activity-cold.png', 'cold.png'),
        ('artifacts/desktop/import-activity-withdrawn.png', 'withdrawn.png'),
        ('.local/1116-import-activity-first-native.json', 'first-native-before-overview.json'),
    ]:
        shutil.copyfile(ROOT / source, OUT / destination)
    logs = {
        '.local/1116-import-activity-root-overview.log': 'root-tests.log',
        '.local/1116-import-activity-scale.log': 'scale-tests.log',
        '.local/1116-import-activity-regression-overview.log': 'regression.log',
        '.local/1116-import-activity-clippy-overview.log': 'clippy.log',
        '.local/1116-import-activity-ui-build.log': 'ui-build.log',
        '.local/1116-import-activity-native-overview-build.log': 'native-build.log',
        '.local/1116-import-activity-native.log': 'native-tests.log',
        '.local/1116-import-activity-first-native.log': 'first-native-before-overview.log',
        '.local/1116-import-activity-check.log': 'first-box-compile-failure.log',
        '.local/1116-import-activity-regression.log': 'first-memory-compile-failure.log',
        '.local/1116-import-activity-regression-j1.log': 'first-logical-action-delta-failure.log',
    }
    for source, destination in logs.items():
        raw = (ROOT / source).read_text(encoding='utf8')
        clean = '\n'.join(line for line in raw.splitlines() if not any(word in line for word in
                        ['LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'])) + '\n'
        (OUT / destination).write_text(clean, encoding='utf8')
    files = ['crates/ingestion/src/batch_jobs.rs', 'crates/app-runtime/src/desktop_batch_imports.rs',
             'crates/app-runtime/src/desktop_import_activity.rs', 'crates/app-runtime/src/desktop_root.rs',
             'crates/app-runtime/src/desktop_root_graph.rs', 'crates/app-runtime/src/desktop_adapter.rs',
             'crates/app-runtime/src/timeline.rs', 'crates/app-runtime/src/lib.rs',
             'crates/app-runtime/tests/desktop_import_activity.rs', 'crates/app-runtime/tests/desktop_batches.rs',
             'crates/app-runtime/tests/artifact_handoff.rs', 'crates/app-runtime/tests/cases/native_timeline.rs',
             'apps/windows/src/features/events/EventReader.tsx', 'evals/modules/UIW/import-activity-native.cjs',
             'specs/ingestion/import-activities.md', 'tools/build/record-import-activity.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'actual_default_root': True,
               'actual_appcontainer_parser': True, 'native_ui_checks_passed': 9,
               'regression_tests_passed': 60, 'default_tests_ignored': 10,
               'explicit_root_tests_passed': 2, 'explicit_scale_tests_passed': 1,
               'unique_rust_cases_passed': 62, 'root_normal_case_also_in_regression': True,
               'strict_clippy_passed': True, 'binary_sha256': native['binary_sha256'],
               'actual_native_cold_restart': True, 'overview_includes_native_imports': True,
               'logical_action_delta_deduplicated': True,
               'timeline_native_ipc_p95_ms': native['metrics']['timeline_ipc_p95_ms'],
               'small_root_timeline_p95_ms': actual['timeline_query_p95_ms'],
               'hundred_sources_timeline_p95_ms': scale['timeline_p95_ms'],
               'hundred_sources_calendar_p95_ms': scale['calendar_p95_ms'],
               'hundred_sources_graph_p95_ms': scale['graph_overview_p95_ms'],
               'samples_each': 30, 'model_quality_test': False,
               'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['Authored 100-source debug sample; no large-library or inference SLA claim.',
                          'Detail is bounded to 64 sources/8 units each/48KiB text, graph to 100 nodes.',
                          'Overview first page includes at most 8 recent authorized import batches.',
                          'Raw audio/image playback for import activities remains unavailable.',
                          'General facts/entities memory and all notification producers remain unfinished.',
                          'Current batch ledger capacity is 64 batches; range query fails over 10000 results.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
