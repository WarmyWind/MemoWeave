"""Freeze the graph event CSS collision fix independently of backend evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/ING/evidence-progress/import-activity-layout'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    if OUT.exists():
        raise SystemExit('Frozen layout increment exists; use a new directory.')
    native = json.loads((ROOT / 'artifacts/desktop/import-activity-layout-native.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 10 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    dimensions = native['metrics']['graph_node_dimensions']
    assert len(dimensions) == 7 and any(d['kind'] == 'graph-kind-event' for d in dimensions)
    assert all(140 <= d['width'] <= 180 and 50 <= d['height'] <= 140 and not d['timeline_event_class'] for d in dimensions)
    assert native['metrics']['actual_native_cold_restart'] and native['metrics']['overview']['center'] is None
    for source in ['.local/1116-import-activity-layout-ui-build.log', '.local/1116-import-activity-layout-native-overview-build.log']:
        log = (ROOT / source).read_text(encoding='utf8')
        assert ('Finished `dev` profile' in log or 'built in' in log) and 'error:' not in log
    OUT.mkdir(parents=True)
    for source, destination in [
        ('artifacts/desktop/import-activity-layout-native.json', 'native.json'),
        ('artifacts/desktop/import-activity-layout-node-bounds.png', 'node-bounds.png'),
        ('artifacts/desktop/import-activity-layout-overview.png', 'overview.png'),
        ('artifacts/desktop/import-activity-layout-cold.png', 'cold.png'),
        ('.local/1116-import-activity-layout-ui-build.log', 'ui-build.log'),
        ('.local/1116-import-activity-layout-native.log', 'native-tests.log'),
    ]:
        shutil.copyfile(ROOT / source, OUT / destination)
    raw = (ROOT / '.local/1116-import-activity-layout-native-overview-build.log').read_text(encoding='utf8')
    (OUT / 'native-build.log').write_text('\n'.join(line for line in raw.splitlines() if not any(word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
    files = ['apps/windows/src/features/graph/MemoryGraphPane.tsx', 'apps/windows/src/features/graph/graph.css',
             'apps/windows/src/style.css', 'evals/modules/UIW/import-activity-layout-native.cjs',
             'tools/build/record-import-activity-layout.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'native_checks_passed': 10,
               'binary_sha256': native['binary_sha256'], 'graph_nodes_measured': 7,
               'event_node_width_css_px': next(d['width'] for d in dimensions if d['kind'] == 'graph-kind-event'),
               'all_node_widths_between_140_and_180_css_px': True,
               'timeline_event_class_on_graph_nodes': False, 'actual_native_cold_restart': True,
               'backend_evidence': '../import-activity/metrics.json', 'backend_changed': False,
               'original_layout_issue_retained_in_prior_screenshots': True,
               'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['Default zoom and 7 actual nodes; not large-graph layout quality acceptance.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
