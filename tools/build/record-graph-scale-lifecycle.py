"""Freeze GRA scale, genuine neighborhood cycles and native revision evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/GRA/evidence-progress/scale-lifecycle'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def counts(file):
    raw = (ROOT / file).read_text(encoding='utf8')
    assert 'FAILED' not in raw
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    return [sum(int(row[i]) for row in rows) for i in range(3)]


def clean_log(source, name):
    raw = (ROOT / source).read_text(encoding='utf8')
    (OUT / name).write_text('\n'.join(line for line in raw.splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:']))+'\n', encoding='utf8')


def main():
    if OUT.exists():
        raise SystemExit('Frozen scale/lifecycle evidence exists; use a new directory.')
    native = json.loads((ROOT / 'artifacts/desktop/graph-neighborhood-native.json').read_text(encoding='utf8'))
    browser = json.loads((ROOT / 'artifacts/desktop/graph-neighborhood-browser-perf.json').read_text(encoding='utf8'))
    scale = json.loads((ROOT / 'artifacts/graph/scale/metrics.json').read_text(encoding='utf8'))
    processes = json.loads((ROOT / 'artifacts/graph/scale/all-process-results.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 11 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['actual_model'] == 'gpt-6.1-sol' and native['actual_default_native'] and native['actual_pi_ai']
    assert native['binary_sha256'] == sha(ROOT / native['binary_file']) == browser['binary_sha256']
    assert browser['source_native_sha256'] == sha(ROOT / 'artifacts/desktop/graph-neighborhood-native.json')
    assert browser['actual_browser_layout'] and browser['reused_private_profile'] and not browser['new_model_inference']
    assert browser['successful_model_receipts_unchanged'] and not browser['errors'] and not browser['networkErrors']
    assert browser['cycles'] == 100 and browser['native_queries'] >= 200 and len(browser['samples']) == 100
    assert scale['input_nodes'] == 10000 and scale['input_edges'] == 30000 and scale['passes_hot_target']
    assert scale['hot_projection']['samples'] == scale['cold_projection']['samples'] == 30
    assert len(processes) == 32 and all(p['exit_code'] == 0 for p in processes)
    assert sha(ROOT / 'target/release/examples/graph_scale.exe') == scale['binary_sha256']
    for path, digest in scale['source_sha256'].items():
        assert sha(ROOT / path) == digest, path
    assert sha(ROOT / 'artifacts/graph/scale/authored-10000-30000.json') == scale['fixture_sha256']
    assert counts('.local/1116-graph-neighborhood-owner-tests.log') == [6, 0, 0]
    assert counts('.local/1116-graph-neighborhood-root-regression.log') == [33, 0, 4]
    assert counts('.local/1116-graph-neighborhood-root-tests-admission-fixed.log') == [9, 0, 0]
    root_log = (ROOT / '.local/1116-graph-neighborhood-root-tests-admission-fixed.log').read_text(encoding='utf8')
    handle_curve = json.loads(re.search(r'GRAPH_NATIVE_HANDLES=(\[[^\n]+\])', root_log).group(1))
    assert [r['native_metadata_handles'] for r in handle_curve] == [20, 40, 60, 64, 64]
    m = native['metrics']
    assert m['actual_expansion_cycles'] == 100 and m['actual_native_neighborhood_queries'] >= 200
    one, two = m['first_hop_graph'], m['second_hop_graph']
    assert len(one['nodes']) < len(two['nodes']) <= 300 and one['center'] == two['center']
    curve = m['expansion_resources']
    assert [r['cycle'] for r in curve] == [0, 20, 40, 60, 80, 100]
    assert curve[-1]['used_js_heap_bytes']-curve[0]['used_js_heap_bytes'] < 8*1024*1024
    assert curve[-1]['host']['handles'] <= curve[0]['host']['handles'] + 64
    assert curve[-1]['dom']['nodes'] <= curve[0]['dom']['nodes'] + 100
    for source, marker in [('.local/1116-graph-neighborhood-clippy.log', 'Finished `dev` profile'),
                           ('.local/1116-graph-neighborhood-native-build.log', 'Finished `dev` profile'),
                           ('.local/1116-graph-neighborhood-ui-build.log', 'built in')]:
        raw = (ROOT / source).read_text(encoding='utf8')
        assert marker in raw and 'error:' not in raw
    OUT.mkdir(parents=True)
    for source, name in [('artifacts/desktop/graph-neighborhood-native.json', 'native.json'),
                         ('artifacts/desktop/graph-neighborhood-browser-perf.json', 'browser-perf.json'),
                         ('artifacts/graph/scale/metrics.json', 'scale.json'),
                         ('artifacts/graph/scale/all-process-results.json', 'scale-all-process-results.json')]:
        shutil.copyfile(ROOT / source, OUT / name)
    for name in ['expanded', 'collapsed', 'fact', 'quote', 'public', 'cold', 'withdrawn', 'browser-layout']:
        shutil.copyfile(ROOT / f'artifacts/desktop/graph-neighborhood-{name}.png', OUT / f'{name}.png')
    for source, name in [('.local/1116-graph-neighborhood-owner-tests.log', 'owner-tests.log'),
                         ('.local/1116-graph-neighborhood-root-regression.log', 'root-default-tests.log'),
                         ('.local/1116-graph-neighborhood-root-tests-admission-fixed.log', 'explicit-root-tests.log'),
                         ('.local/1116-graph-neighborhood-root-tests.log', 'initial-fixture-signature-compile-failure.log'),
                         ('.local/1116-graph-neighborhood-root-tests-fixed.log', 'initial-fixture-evidence-rejection.log'),
                         ('.local/1116-graph-scale-build-final.log', 'scale-build.log'),
                         ('.local/1116-graph-neighborhood-native.log', 'native-tests.log'),
                         ('.local/1116-graph-neighborhood-browser-perf.log', 'browser-perf.log'),
                         ('.local/1116-graph-neighborhood-clippy.log', 'clippy.log'),
                         ('.local/1116-graph-neighborhood-native-build.log', 'native-build.log'),
                         ('.local/1116-graph-neighborhood-ui-build.log', 'ui-build.log')]:
        clean_log(source, name)
    files = ['Cargo.lock', 'crates/memory-graph/Cargo.toml', 'crates/memory-graph/src/lib.rs',
             'crates/memory-graph/examples/graph_scale.rs', 'crates/memory-graph/tests/projection.rs',
             'crates/app-runtime/src/desktop_root_graph.rs', 'crates/app-runtime/src/desktop_root.rs',
             'crates/app-runtime/src/desktop_adapter.rs', 'crates/app-runtime/src/desktop_graph_reader_tests.rs',
             'crates/app-runtime/src/desktop_graph_reader.rs', 'crates/app-runtime/src/desktop_graph_memory.rs',
             'crates/app-runtime/src/native_user_input.rs', 'crates/desktop-api/src/lib.rs',
             'apps/windows/src/bridge.ts', 'apps/windows/src/features/graph/MemoryGraphPane.tsx',
             'apps/windows/src/features/graph/graph.css', 'apps/windows/src/features/graph/layout.ts',
             'evals/modules/UIW/graph-neighborhood-native.cjs', 'evals/modules/UIW/graph-neighborhood-browser-perf.cjs',
             'evals/modules/GRA/scale.py', 'specs/graph/README.md', 'specs/graph/validation.md',
             'tools/build/record-graph-scale-lifecycle.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT/p) for p in files}, indent=2)+'\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'native_checks_passed': 11,
               'owner_tests_passed': 6, 'root_default_passed': 33, 'explicit_root_passed': 9,
               'unique_rust_tests_passed': 43, 'overlap': 'Five graph Root cases repeat in the default Root run.',
               'default_ignored': 4, 'explicitly_run_default_ignored': 4,
               'actual_neighborhood_cycles': 100, 'actual_neighborhood_queries': m['actual_native_neighborhood_queries'],
               'actual_neighborhood_nodes': [len(one['nodes']),len(two['nodes'])],
               'resource_curve': curve, 'post_gc_js_heap_delta_bytes': curve[-1]['used_js_heap_bytes']-curve[0]['used_js_heap_bytes'],
               'native_media_handle_curve': handle_curve, 'native_media_handle_cap': 64,
               'browser_timing_independent_cycles': 100, 'browser_layout_per_cycle': browser['layout_cpu_per_two_query_cycle'],
               'browser_style_per_cycle': browser['style_cpu_per_cycle'], 'browser_ui_cycle': browser['ui_cycle'],
               'browser_ipc_end_to_end': browser['ipc_end_to_end'],
               'scale': scale, 'native_binary_sha256': native['binary_sha256'],
               'actual_same_event_correction_reopen_and_source_delete': True,
               'native_user_correction_uses_production_input_port': True,
               'actual_model': 'gpt-6.1-sol', 'actual_provider': 'openai_codex',
               'screenshots_reviewed': ['expanded','collapsed','fact','quote','public','cold','withdrawn','browser-layout'],
               'card_acceptance': 'GRA-004 scale/revision/lifecycle scope; implemented and self-reviewed by Codex',
               'MVP_complete': False,
               'limits': ['Scale benchmark uses a fixed authored 10000-node/30000-edge snapshot and real GRA, not a full 10000-record Root database.',
                          'Cold means a new process; OS file cache was not forcibly evicted.',
                          'Native expand/collapse covers 7/14 genuine nodes within the current owner page; not 300 DOM nodes or cross-page expansion.',
                          'Second independent 100-cycle run adds browser timing without new inference; not new independent functional scenarios.',
                          'Browser layout/style values are CPU for two-query cycles, not frame latency or pure layoutGraph computation.',
                          'Host memory is not the combined WebView/model process tree.',
                          'UIW-009 300-node interaction/accessibility and full work understanding remain.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    print(json.dumps({k:v for k,v in metrics.items() if k not in ['resource_curve','scale']}))


if __name__ == '__main__':
    main()
