"""Freeze source-backed graph, exact reader and real Codex/Pi integration evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/GRA/evidence-progress/memory-facts'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def counts(source):
    raw = (ROOT / source).read_text(encoding='utf8')
    assert 'FAILED' not in raw
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    return [sum(int(row[i]) for row in rows) for i in range(3)]


def clean_log(source, target):
    raw = (ROOT / source).read_text(encoding='utf8')
    (OUT / target).write_text('\n'.join(line for line in raw.splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')


def main():
    if OUT.exists():
        raise SystemExit('Frozen graph memory evidence exists; use a new directory.')
    native = json.loads((ROOT / 'artifacts/desktop/memory-facts-graph-native.json').read_text(encoding='utf8'))
    first = json.loads((ROOT / 'artifacts/desktop/memory-facts-graph-first-hook-failure.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 10 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert len(first['checks']) == 9 and 'frozen native invoke' in first['error']
    assert native['actual_default_native'] and native['actual_appcontainer_parser'] and native['actual_pi_ai']
    assert native['actual_model'] == 'gpt-6.1-sol'
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    m = native['metrics']
    assert m['actual_cold_restart'] and m['actual_native_response_held'] and m['actual_held_response_suppressed']
    assert m['actual_public_source'] and len(m['model_receipts']) == 2
    assert all(r['state'] == 'completed' and r['result']['provider'] == 'openai_codex' and
               r['result']['model'] == 'gpt-6.1-sol' and r['result']['complete'] for r in m['model_receipts'])
    assert m['budget_detail']['fact']['state'] == 'unconfirmed'
    assert not m['budget_detail']['fact']['confirmed_fields']
    assert '200.00' in json.dumps(m['budget_detail']['fact']['fields'])
    assert '未知' in m['budget_detail']['fact']['effective_time']
    assert not any(n['kind'] in ['person', 'project'] for n in m['graph']['nodes'])
    assert counts('.local/1116-memory-graph-regressions.log') == [96, 0, 5]
    assert counts('.local/1116-memory-graph-root-final.log') == [31, 0, 3]
    assert counts('.local/1116-memory-graph-public-root-final.log') == [6, 0, 0]
    assert counts('.local/1116-memory-source-facts-tests-final.log') == [5, 0, 0]
    for source, marker in [('.local/1116-memory-graph-clippy-accepted.log', 'Finished `dev` profile'),
                           ('.local/1116-memory-graph-native-build.log', 'Finished `dev` profile'),
                           ('.local/1116-memory-graph-ui-build-final.log', 'built in')]:
        raw = (ROOT / source).read_text(encoding='utf8')
        assert marker in raw and 'error:' not in raw
    OUT.mkdir(parents=True)
    for source, target in [('artifacts/desktop/memory-facts-graph-native.json', 'native.json'),
                           ('artifacts/desktop/memory-facts-graph-first-hook-failure.json', 'initial-native-hook-failure.json'),
                           ('artifacts/desktop/memory-facts-graph-first-hook-failure.png', 'initial-native-hook-failure.png')]:
        shutil.copyfile(ROOT / source, OUT / target)
    for name in ['fact', 'quote', 'public', 'cold', 'withdrawn']:
        shutil.copyfile(ROOT / f'artifacts/desktop/memory-facts-graph-{name}.png', OUT / f'{name}.png')
    for source, target in [('.local/1116-memory-graph-regressions.log', 'owner-regressions.log'),
                           ('.local/1116-memory-graph-root-final.log', 'root-regressions.log'),
                           ('.local/1116-memory-graph-public-root-final.log', 'explicit-public-root-tests.log'),
                           ('.local/1116-memory-source-facts-tests-final.log', 'final-source-facts-tests.log'),
                           ('.local/1116-graph-reader-root-tests.log', 'initial-root-borrow-compile-failure.log'),
                           ('.local/1116-graph-reader-root-tests-fixed.log', 'initial-native-resource-fixture-failure.log'),
                           ('.local/1116-graph-reader-root-diagnose.log', 'resource-fixture-diagnosis.log'),
                           ('.local/1116-memory-graph-clippy.log', 'initial-clippy-test-clones.log'),
                           ('.local/1116-memory-facts-graph-first-hook-failure.log', 'initial-native-hook-failure.log'),
                           ('.local/1116-memory-facts-graph-native-final.log', 'native-tests.log'),
                           ('.local/1116-memory-graph-clippy-accepted.log', 'clippy.log'),
                           ('.local/1116-memory-graph-native-build.log', 'native-build.log'),
                           ('.local/1116-memory-graph-ui-build-final.log', 'ui-build.log')]:
        clean_log(source, target)
    files = ['Cargo.lock', 'crates/memory/src/source_facts.rs', 'crates/memory/src/lib.rs',
             'crates/memory/tests/source_facts.rs', 'crates/ingestion/src/source_store.rs',
             'crates/memory-graph/src/lib.rs', 'crates/desktop-api/src/lib.rs',
             'crates/app-runtime/src/desktop_adapter.rs', 'crates/app-runtime/src/desktop_root.rs',
             'crates/app-runtime/src/desktop_root_graph.rs', 'crates/app-runtime/src/event_details.rs',
             'crates/app-runtime/src/desktop_graph_memory.rs', 'crates/app-runtime/src/desktop_graph_reader.rs',
             'crates/app-runtime/src/desktop_graph_reader_tests.rs',
             'apps/windows/src/bridge.ts', 'apps/windows/src/features/graph/MemoryGraphPane.tsx',
             'apps/windows/src/features/graph/GraphNodeReader.tsx', 'apps/windows/src/features/graph/graph.css',
             'apps/windows/src/features/evidence/SourceDrawer.tsx', 'specs/graph/README.md',
             'evals/modules/UIW/memory-facts-graph-native.cjs', 'tools/build/record-memory-facts-graph.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    assets = ['data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md',
              'data/public/raw/microsoft-PowerToys/doc/specs/workflow.png',
              'data/public/derived/asr-comparison/aishell4-L_R003S01C02-006-M-125.wav']
    (OUT / 'input-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in assets}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'native_checks_passed': 10,
               'owner_regressions_passed': 96, 'root_default_passed': 31, 'explicit_public_root_passed': 6,
               'final_source_facts_passed': 5, 'unique_rust_tests_passed': 130,
               'test_overlap': 'Three non-public Root cases repeat in explicit-public run; five final MEM cases repeat owner regression.',
               'default_ignored': 8, 'explicitly_run_default_ignored': 3, 'ignored_not_run': 5,
               'actual_model': 'gpt-6.1-sol', 'actual_provider': 'openai_codex',
               'binary_sha256': native['binary_sha256'], 'build_profile': 'dev-unoptimized',
               'actual_graph_nodes': len(m['graph']['nodes']), 'actual_graph_edges': len(m['graph']['edges']),
               'actual_fact_nodes': sum(n['kind'] == 'fact' for n in m['graph']['nodes']),
               'actual_model_receipts': m['model_receipts'], 'graph_ipc': m['graph_ipc'], 'fact_reader_ipc': m['fact_reader_ipc'],
               'exact_budget_evidence': True, 'business_time_kept_unknown': True,
               'actual_cold_restart': True, 'native_mid_assembly_permission_revocation_denies': True,
               'actual_http_response_delayed_then_suppressed_after_withdrawal': True,
               'actual_root_public_media_exact_bytes': True, 'actual_root_expired_original_retained_text': True,
               'screenshots_reviewed': ['fact', 'quote', 'public', 'cold', 'withdrawn'],
               'card_acceptance': 'GRA-003 integration scope; implemented and self-reviewed by Codex',
               'MVP_complete': False,
               'limits': ['One actual public work document and one authored budget control; not general model quality acceptance.',
                          'Public WAV/PNG are genuine bytes; retained transcript/image text in Root fixtures is authored and does not validate ASR/OCR.',
                          'Root retention test uses an actually expired retention record; it is not a multi-day natural observation.',
                          'IPC timings cover the measured small graph; not 10000-node/30000-edge or whole-machine memory acceptance.',
                          'First native hook could not replace frozen Tauri invoke; final run delays a genuine HTTP IPC response through CDP.',
                          'Full UIW-009/GRA-004, general work understanding and the complete MVP remain.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    print(json.dumps({k: v for k, v in metrics.items() if k != 'actual_model_receipts'}))


if __name__ == '__main__':
    main()
