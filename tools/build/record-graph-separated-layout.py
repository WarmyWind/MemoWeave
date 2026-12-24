"""Freeze actual WebView geometry/heap and pure layout measurements separately."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/GRA/evidence-progress/separated-layout'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    if OUT.exists():
        raise SystemExit('Frozen geometry evidence exists; use a new directory.')
    actual = json.loads((ROOT / 'artifacts/desktop/graph-separated-native.json').read_text(encoding='utf8'))
    pure = json.loads((ROOT / 'artifacts/desktop/graph-layout.json').read_text(encoding='utf8'))
    assert len(actual['checks']) == 11 and all(c['passed'] for c in actual['checks']) and not actual['errors']
    assert actual['actual_default_native'] and actual['actual_appcontainer_parser']
    assert sha(ROOT / actual['binary_file']) == actual['binary_sha256']
    assert len(pure['checks']) == 11 and all(c['passed'] for c in pure['checks'])
    assert pure['source_sha256'] == sha(ROOT / 'apps/windows/src/features/graph/layout.ts')
    m = actual['metrics']
    assert m['actual_filter_hide_show_cycles'] == 100 and m['actual_native_cold_restart']
    curve = m['graph_heap_curve']
    assert [p['cycle'] for p in curve] == [0, 20, 40, 60, 80, 100]
    assert curve[-1]['used_bytes'] - curve[0]['used_bytes'] < 8 * 1024 * 1024
    OUT.mkdir(parents=True)
    for source, target in [('artifacts/desktop/graph-separated-native.json', 'native.json'),
                           ('artifacts/desktop/graph-layout.json', 'layout.json'),
                           ('artifacts/desktop/graph-separated-geometry.png', 'geometry.png'),
                           ('artifacts/desktop/graph-separated-overview.png', 'overview.png'),
                           ('artifacts/desktop/graph-separated-cold.png', 'cold.png'),
                           ('.local/1116-graph-layout-ui-build.log', 'ui-build.log'),
                           ('.local/1116-graph-separated-native.log', 'native-tests.log')]:
        shutil.copyfile(ROOT / source, OUT / target)
    raw = (ROOT / '.local/1116-graph-separated-native-overview-build.log').read_text(encoding='utf8')
    assert 'Finished `dev` profile' in raw and 'error:' not in raw
    (OUT / 'native-build.log').write_text('\n'.join(line for line in raw.splitlines() if not any(w in line for w in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')
    files = ['apps/windows/src/features/graph/MemoryGraphPane.tsx', 'apps/windows/src/features/graph/layout.ts',
             'apps/windows/src/features/graph/graph.css', 'evals/modules/GRA/layout.cjs',
             'evals/modules/UIW/graph-separated-native.cjs', 'tools/build/record-graph-separated-layout.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'native_checks_passed': 11, 'pure_layout_checks_passed': 11,
               'binary_sha256': actual['binary_sha256'], 'actual_nodes': len(m['initial_graph_geometry']),
               'actual_zoom_levels': [0.5, 1, 2], 'actual_filter_hide_show_cycles': 100,
               'post_gc_js_heap_curve': curve, 'post_gc_js_heap_delta_bytes': curve[-1]['used_bytes'] - curve[0]['used_bytes'],
               'pure_layout_timings': pure['timings'], 'pure_node_rss_bytes': pure['rss_bytes'],
               'actual_native_cold_restart': True, 'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['Browser geometry and heap cover 7 actual nodes, not 300 DOM nodes.',
                          'Pure 300-node layout timing/RSS includes the TypeScript transpiler; not browser/whole-process memory.',
                          '100 filter hide/show cycles are not 100 backend graph expansions.',
                          '10000-node/30000-edge, revision and lifecycle acceptance remains.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
