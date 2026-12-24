"""Freeze UIW-009 real Root traversal and explicitly authored native UI scale input."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/UIW/evidence-progress/graph-accessibility'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(file):
    return json.loads((ROOT / file).read_text(encoding='utf8'))


def counts(file):
    raw = (ROOT / file).read_text(encoding='utf8')
    assert 'FAILED' not in raw
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    assert rows, file
    return [sum(int(row[i]) for row in rows) for i in range(3)]


def clean_log(source, name):
    raw = (ROOT / source).read_text(encoding='utf8')
    (OUT / name).write_text('\n'.join(line for line in raw.splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:']))+'\n', encoding='utf8')


def main():
    assert not OUT.exists(), 'Frozen evidence exists; use a new directory.'
    scale = read('artifacts/desktop/graph-accessibility-native.json')
    native = read('artifacts/desktop/graph-root-traversal-native.json')
    navigation = read('artifacts/desktop/graph-navigation.json')
    fixture = read('artifacts/desktop/graph-root-ui-fixture.json')
    for report, count in [(scale, 7), (native, 7), (navigation, 5)]:
        assert len(report['checks']) == count and all(c['passed'] for c in report['checks'])
        assert not report.get('errors')
    assert scale['authored_ui_contract'] and scale['actual_windows_uia'] and not scale['production_root']
    assert native['actual_default_root'] and native['fresh_production_binary']
    assert not native['current_renderer_on_pinned_root'] and not native['actual_model_inference']
    for report in [scale, native]:
        assert sha(ROOT / report['binary_file']) == report['binary_sha256']
    for file, digest in navigation['source_sha256'].items():
        assert sha(ROOT/file) == digest, file
    assert fixture['new_model_inference'] is False and fixture['authored_contact_relation']
    assert not fixture['speaker_identity_inferred'] and fixture['simulated_actions'] == 34
    assert sha(ROOT / fixture['asr_result_replayed_from']) == fixture['asr_result_sha256']
    assert native['metrics']['actual_timeline']['items']
    assert len(native['metrics']['actual_graph']['nodes']) == 5
    assert native['metrics']['scroll_before'] > 100 and abs(native['metrics']['scroll_delta']) < 2
    assert native['metrics']['actual_muted_playback'] and native['metrics']['memory_withdrawal_denies']
    m = scale['metrics']
    assert m['initial_geometry']['nodes'] == 300
    assert m['accessibility']['actual_ax_buttons'] == m['accessibility']['keyboard_nodes_visited'] == 300
    assert m['accessibility']['actual_windows_uia']['list_items'] == 300
    switching = m['switching']
    assert len(switching['samples']) == 100
    assert [p['switch'] for p in switching['curve']] == [0, 20, 40, 60, 80, 100]
    assert switching['curve'][-1]['heap']-switching['curve'][0]['heap'] < 12*1024*1024
    assert switching['curve'][-1]['dom']['nodes'] <= switching['curve'][0]['dom']['nodes']+32
    rust = {
        'root_default': counts('.local/1116-graph-accessibility-root-default-tests.log'),
        'root_graph_explicit': counts('.local/1116-graph-accessibility-root-graph-tests.log'),
        'bootstrap': counts('.local/1116-graph-accessibility-bootstrap-tests.log'),
        'ipc_bridge': counts('.local/1116-graph-accessibility-bridge-tests.log'),
    }
    assert rust['root_default'] == [33, 0, 5], rust
    assert rust['root_graph_explicit'] == [10, 0, 0], rust
    assert rust['bootstrap'] == [5, 0, 0], rust
    assert rust['ipc_bridge'][0] > 0 and rust['ipc_bridge'][1:] == [0, 0], rust
    successful_logs = [
        ('.local/1116-graph-accessibility-final-native-build.log', 'native-build.log', 'Finished `dev` profile'),
        ('.local/1116-graph-accessibility-final-clippy.log', 'clippy.log', 'Finished `dev` profile'),
        ('.local/1116-graph-accessibility-ui-build-hidden-fixed.log', 'ui-build.log', 'built in'),
        ('.local/1116-graph-accessibility-final-300-native.log', 'ui-contract-native.log', 'PASS'),
        ('.local/1116-graph-root-traversal-final-native.log', 'root-native.log', 'PASS'),
        ('.local/1116-graph-accessibility-root-default-tests.log', 'root-default-tests.log', 'test result: ok.'),
        ('.local/1116-graph-accessibility-root-graph-tests.log', 'root-graph-tests.log', 'test result: ok.'),
        ('.local/1116-graph-accessibility-bootstrap-tests.log', 'bootstrap-tests.log', 'test result: ok.'),
        ('.local/1116-graph-accessibility-bridge-tests.log', 'ipc-bridge-tests.log', 'test result: ok.'),
    ]
    for file, _, marker in successful_logs:
        raw = (ROOT/file).read_text(encoding='utf8')
        assert marker in raw and 'error:' not in raw, file
    OUT.mkdir(parents=True)
    for file, name in [
        ('artifacts/desktop/graph-accessibility-native.json', 'ui-contract-native.json'),
        ('artifacts/desktop/graph-root-traversal-native.json', 'root-native.json'),
        ('artifacts/desktop/graph-navigation.json', 'navigation.json'),
    ]:
        shutil.copyfile(ROOT/file, OUT/name)
    # Never archive the private profile's absolute path or its database.
    fixture.pop('profile')
    (OUT/'fixture.json').write_text(json.dumps(fixture, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    screenshots = []
    for prefix, names in [
        ('graph-accessibility', ['300', 'zoom', 'keyboard', 'list', 'after-100', 'withdrawn']),
        ('graph-root-traversal', ['graph', 'person', 'document', 'audio', 'return', 'withdrawn']),
    ]:
        for name in names:
            filename = f'{prefix}-{name}.png'
            shutil.copyfile(ROOT/'artifacts/desktop'/filename, OUT/filename)
            screenshots.append(filename)
    for file, name, _ in successful_logs:
        clean_log(file, name)
    failures = [
        ('.local/1116-graph-accessibility-first-manifest-failure.log', 'first-manifest-failure.log'),
        ('.local/1116-graph-accessibility-first-banner-failure.log', 'first-banner-failure.log'),
        ('.local/1116-graph-accessibility-first-pan-failure.log', 'first-pan-failure.log'),
        ('.local/1116-graph-accessibility-first-resource-assertion-failure.log', 'first-resource-assertion-failure.log'),
        ('.local/1116-graph-accessibility-first-footer-layout-failure.log', 'first-footer-layout-failure.log'),
        ('.local/1116-graph-root-ui-fixture-low-memory.log', 'first-fixture-source-uniqueness-failure.log'),
        ('.local/1116-graph-accessibility-production-final-build.log', 'production-dependency-metadata-failure.log'),
        ('.local/1116-graph-accessibility-production-final-recompile.log', 'production-memory-map-failure.log'),
        ('.local/1116-graph-accessibility-production-small-metadata.log', 'production-transitive-metadata-failure.log'),
        ('.local/1116-graph-accessibility-production-compact-profile.log', 'compact-profile-windows-allocation-failure.log'),
        ('.local/1116-graph-accessibility-production-isolated-metadata.log', 'isolated-metadata-build-failure.log'),
        ('.local/1116-graph-accessibility-production-core-no-incremental.log', 'nonincremental-core-build-failure.log'),
        ('.local/1116-graph-accessibility-production-thin-host-entry.log', 'thin-host-entry-build-failure.log'),
        ('.local/1116-graph-accessibility-unified-targets-build.log', 'unified-targets-memory-map-failure.log'),
        ('.local/1116-graph-root-ui-fixture.log', 'initial-fixture-borrow-compile-failure.log'),
        ('.local/1116-graph-root-ui-fixture-borrow-fixed.log', 'fixture-llvm-memory-failure.log'),
        ('.local/1116-graph-contract-native-build.log', 'initial-ui-contract-compile-failure.log'),
    ]
    for file, name in failures:
        clean_log(file, name)
    shutil.copyfile(ROOT/'.local/1116-graph-accessibility-idle-avd-shutdown.json', OUT/'idle-owned-avd-shutdown.json')
    for name in ['first-banner-failure', 'first-pan-failure', 'first-resource-assertion-failure', 'first-footer-layout-failure']:
        for extension in ['json', 'png']:
            source = ROOT / f'artifacts/desktop/graph-accessibility-{name}.{extension}'
            if source.exists():
                shutil.copyfile(source, OUT/source.name)
    sources = [
        'Cargo.lock', 'apps/windows/src-tauri/Cargo.toml', 'apps/windows/src-tauri/build.rs',
        'apps/windows/src-tauri/examples/graph-contract.rs', 'apps/windows/src/main.tsx',
        'apps/windows/src-tauri/src/main.rs', 'apps/windows/src-tauri/src/lib.rs',
        'apps/windows/src/bridge.ts', 'apps/windows/src/style.css',
        'apps/windows/src/features/graph/GraphSurface.tsx', 'apps/windows/src/features/graph/MemoryGraphPane.tsx',
        'apps/windows/src/features/graph/GraphNodeReader.tsx', 'apps/windows/src/features/graph/navigation.ts',
        'apps/windows/src/features/graph/presentation.ts', 'apps/windows/src/features/graph/layout.ts',
        'apps/windows/src/features/graph/graph.css', 'crates/desktop-api/src/lib.rs',
        'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_graph_reader_tests.rs',
        'crates/app-runtime/src/desktop_graph_ui_fixture_tests.rs', 'evals/modules/UIW/graph-navigation.cjs',
        'evals/modules/UIW/graph-accessibility-native.cjs', 'evals/modules/UIW/graph-accessibility.ps1',
        'evals/modules/UIW/graph-root-traversal-native.cjs', 'specs/desktop-ui/graph-interaction.md',
        'tools/build/record-graph-accessibility.py',
        'specs/desktop-ui/shell.md', 'specs/graph/validation.md',
    ]
    digests = {file: sha(ROOT/file) for file in sources}
    (OUT/'source-sha256.json').write_text(json.dumps(digests, indent=2)+'\n', encoding='utf8')
    (ROOT/'artifacts/desktop/graph-accessibility-source-sha256.json').write_text(json.dumps(digests, indent=2)+'\n', encoding='utf8')
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(), 'card': 'UIW-009',
        'card_acceptance': 'Implemented and self-reviewed by Codex; V1 V2 V3 scope only.',
        'actual_root_native_checks': 7, 'authored_300_node_native_checks': 7,
        'actual_navigation_helper_checks': 5, 'rust': rust,
        'unique_rust_tests_passed': sum(v[0] for v in rust.values())-5,
        'rust_overlap': 'Five graph Root functions also occur in the default Root run; not counted twice.',
        'default_ignored': 5, 'explicitly_run_default_ignored': 5,
        'root_binary_sha256': native['binary_sha256'], 'ui_contract_binary_sha256': scale['binary_sha256'],
        'actual_graph_nodes': len(native['metrics']['actual_graph']['nodes']),
        'timeline_scroll_before': native['metrics']['scroll_before'],
        'timeline_scroll_after': native['metrics']['scroll_after'],
        'timeline_scroll_delta': native['metrics']['scroll_delta'],
        'actual_muted_audio_seconds': native['metrics']['actual_audio_duration'],
        'actual_windows_uia_nodes': 300, 'actual_browser_ax_nodes': 300,
        'layout_cpu_ms_per_switch': switching['layout_ms'],
        'ui_interaction_ms_per_switch': switching['interaction_ms'],
        'raf_interval_ms': switching['raf_interval_ms'],
        'resource_curve': switching['curve'],
        'post_gc_heap_delta_bytes': switching['curve'][-1]['heap']-switching['curve'][0]['heap'],
        'screenshots_reviewed': screenshots, 'MVP_complete': False,
        'limits': [
            '300 nodes/600 edges are explicitly authored UI contract input using real production renderer and native host; not 300 Root records.',
            'Root uses genuine public bytes, previously measured ASR replay, explicit user contact association and simulated import action times; no fresh inference or inferred speaker identity.',
            'Source producer admission uses a compiled fixture; current display policy and retention checks use actual Root.',
            'RAF includes forced GC/accessibility/test overhead; no stable 60fps or release performance claim.',
            'Final 300-node native run overlaps scoped Rust regression compilation on this machine; timing is recorded under that load.',
            'JS heap/DOM counters do not represent combined native/WebView/model memory.',
            'Older compatibility run on a pinned Root is preserved in ignored artifacts and not counted as final fresh production evidence.',
            'Memory-blocked builds were preserved; two verified idle MemoWeave AVDs with completed archived endurance tests were shut down normally, releasing commit space. Metadata quarantine was restored; unrelated applications and the physical phone were not stopped.',
            'Complete MVP, generalized work understanding and other remaining cards are not accepted by this UI card.',
        ],
    }
    (OUT/'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    print(json.dumps({k: v for k, v in metrics.items() if k not in ['resource_curve', 'screenshots_reviewed', 'limits']}, ensure_ascii=False))


if __name__ == '__main__':
    main()
