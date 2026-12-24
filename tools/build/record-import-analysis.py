"""Freeze the automatic import-analysis increment; do not accept whole cards."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/ING/evidence-progress/import-analysis'


def sha(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def clean(path):
    raw = path.read_bytes()
    text = raw.decode('utf-16' if raw[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf8')
    return '\n'.join(line for line in text.splitlines() if not any(
        word in line for word in ('LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:')
    )) + '\n'


def main():
    native_path = ROOT / 'artifacts/desktop/import-analysis-native.json'
    native = json.loads(native_path.read_text(encoding='utf8'))
    root_path = ROOT / 'artifacts/understanding/import-background-analysis.json'
    actual = json.loads(root_path.read_text(encoding='utf8'))
    assert len(native['checks']) == 5 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['visible_answer_verified'] and native['actual_pi_while_importing'] and native['actual_local_understanding']
    assert native['metrics']['pending_when_answered'] > 0
    assert native['metrics']['unfinished_when_second_answered'] > 0
    assert re.search(r'(?<!\d)42(?!\d)',native['metrics']['pi_during_cpu_analysis_answer']['answer'])
    assert '导入期间对话可用' in native['metrics']['pi_answer']['answer']
    assert native['metrics']['pi_answer']['state'] == 'completed'
    assert native['metrics']['mixed_counts'] == {'parsed': 99, 'failed': 1}
    assert sha(ROOT / native['binary_file']) == native['binary_sha256'] == sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert native['model_sha256'] == '7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5'
    assert actual['actual_missing_component_denied'] and actual['lifecycle_handoff_rows_removed']
    assert len(actual['finished']) == 3 and all(r['state'] == 'completed' for r in actual['finished'])
    assert actual['partial_coverage'][0]['state'] == 'partial'
    assert actual['partial_coverage'][0]['result']['processed_units'] == 0
    assert all(r['state'] == 'cancelled' and r['result'] is None for key in ('cancelled', 'withdrawn') for r in actual[key])
    assert actual['actual_tasks_created'] == 0
    assert actual['general_fact_entity_memory_complete'] is False and native['MVP_complete'] is False
    logs = {
        'root-regression.log': ('.local/1115-import-analysis-regression.log', ['test result: ok.']),
        'und-lifecycle.log': ('.local/1115-import-analysis-und-tests.log', ['test result: ok.']),
        'notifications.log': ('.local/1115-import-analysis-notice-tests.log', ['test result: ok.']),
        'actual-root.log': ('.local/1115-import-analysis-actual-root.log', ['test result: ok. 1 passed;']),
        'legacy-actual.log': ('.local/1115-import-analysis-legacy-actual.log', ['test result: ok. 1 passed;']),
        'native.log': ('.local/1115-import-analysis-native.log', ['PASS ' + c['name'] for c in native['checks']]),
        'clippy.log': ('.local/1115-import-analysis-clippy.log', ['Finished `dev` profile']),
        'frontend-build.log': ('.local/1115-import-analysis-ui-build.log', ['built in']),
        'native-build.log': ('.local/1115-import-analysis-native-build.log', ['Finished `dev` profile']),
        'contracts.log': ('.local/1115-import-analysis-contracts.log', ['"golden_cases": 24', '"passed": true']),
    }
    OUT.mkdir(parents=True, exist_ok=True)
    test_counts = {}
    for name, (relative, markers) in logs.items():
        text = clean(ROOT / relative)
        assert all(marker in text for marker in markers), relative
        assert not re.search(r'test result: FAILED|error: could not compile', text), relative
        (OUT / name).write_text(text, encoding='utf8')
        counts = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;', text)
        if counts:
            assert all(int(failed) == 0 for _, failed, _ in counts)
            test_counts[name] = {'passed': sum(int(p) for p, _, _ in counts), 'ignored': sum(int(i) for _, _, i in counts)}
    for artifact, log in [(native_path, ROOT / logs['native.log'][0]), (root_path, ROOT / logs['actual-root.log'][0])]:
        assert artifact.stat().st_mtime_ns >= log.stat().st_mtime_ns - 2_000_000_000, artifact
    for name, value in [('native.json', native), ('actual-root.json', actual)]:
        (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    from jsonschema import Draft7Validator
    schema=json.loads((ROOT/'specs/understanding/import-analysis.schema.json').read_text(encoding='utf8'))
    validator=Draft7Validator(schema)
    for row in actual['finished']+actual['partial_coverage']+actual['cancelled']+actual['withdrawn']+native['metrics']['analysis_receipts']:
        validator.validate(row)
    resources=json.loads((ROOT/'artifacts/understanding/import-analysis-resources.json').read_text(encoding='utf8'))
    assert resources['sample_count']>=30 and resources['not_a_whole_system_peak'] and resources['not_an_inference_latency_benchmark']
    (OUT/'resources.json').write_text(json.dumps(resources,indent=2)+'\n',encoding='utf8')
    (OUT/'legacy-actual.json').write_bytes((ROOT/'artifacts/understanding/default-work.json').read_bytes())
    for name in ['import-analysis-concurrent-chat.png', 'import-analysis-work-concurrent-chat.png', 'import-analysis-waiting-owner.png', 'import-analysis-completed.png']:
        (OUT / name).write_bytes((ROOT / 'artifacts/desktop' / name).read_bytes())
    for pattern in ['1115-import-analysis-*-failure.*', '1115-import-analysis-first-compile.log', '1115-import-analysis-clippy-first.log']:
        for path in (ROOT / '.local').glob(pattern):
            if path.suffix == '.log':
                (OUT / path.name).write_text(clean(path), encoding='utf8')
            else:
                (OUT / path.name).write_bytes(path.read_bytes())
    cuda_log=ROOT/'.local/1115-native-inference-diagnostic.log'
    if cuda_log.exists():
        text=cuda_log.read_text(encoding='utf8')
        assert 'CUDA error: out of memory' in text
        fault={'observed_operator_marker':'CUDA error: out of memory','native_exit_code':3221226505,
            'retained_diagnostic_lines':[line for line in text.splitlines() if 'CUDA error: out of memory' in line or 'generate: n_ctx' in line],
            'smaller_batch_and_temporary_fallback_did_not_pass_full_scenario':True,
            'final_default_UND_device':'cpu','interactive_Pi_model':'owned local Qwen server',
            'does_not_claim_GPU_failure_was_fixed':True}
        (OUT/'model-resource-decision.json').write_text(json.dumps(fault,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    sources = set()
    for pattern in ['crates/app-runtime/src/**/*.rs', 'crates/understanding/src/**/*.rs', 'crates/desktop-api/src/**/*.rs',
                    'crates/notifications/src/**/*.rs', 'crates/ingestion/src/**/*.rs', 'crates/model-gateway/src/**/*.rs',
                    'workers/inference/host/*.py', 'specs/models/**/*.json']:
        sources.update(p for p in ROOT.glob(pattern) if p.is_file())
    sources.update(ROOT / p for p in ['Cargo.lock', 'crates/desktop-api/Cargo.toml', 'crates/app-runtime/tests/desktop_import_analysis.rs',
        'crates/app-runtime/tests/import_analysis_queue.rs', 'apps/windows/src/bridge.ts', 'apps/windows/src/features/import/BatchImports.tsx',
        'apps/windows/src/features/notifications/NotificationCenter.tsx', 'evals/modules/UIW/import-analysis-native.cjs',
        'evals/modules/UIW/native-file-dialog.ps1', 'tools/build/record-import-analysis.py', 'specs/understanding/import-analysis.md'])
    sources.update(ROOT/p for p in ['specs/understanding/import-analysis.schema.json','evals/modules/ING/measure-import-analysis.ps1'])
    (OUT / 'source-sha256.json').write_text(json.dumps({str(p.relative_to(ROOT)).replace('\\', '/'): sha(p) for p in sorted(sources)}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'tests': test_counts, 'native_checks': len(native['checks']),
        'actual_pi_during_pending_imports': native['metrics']['pending_when_answered'],
        'pi_answer_ms': native['metrics']['pi_answer_ms'], 'status_ipc_p95_ms': native['metrics']['status_query_p95_ms'],
        'pi_during_cpu_analysis_ms':native['metrics']['pi_during_cpu_analysis_ms'],
        'status_during_cpu_analysis_p95_ms':native['metrics']['status_during_cpu_analysis_p95_ms'],
        'analysis_snapshot_ipc_p95_ms': native['metrics']['analysis_query_p95_ms'],
        'native_cpu_execution_sources':native['metrics']['cpu_execution_count'],
        'model_resource_samples':resources['sample_count'],
        'observed_model_working_set_max_mib':max(s['working_set_bytes'] for s in resources['samples'])/1048576,
        'observed_model_private_bytes_max_mib':max(s['private_bytes'] for s in resources['samples'])/1048576,
        'complete_receipts': actual['finished'], 'partial_receipts': actual['partial_coverage'],
        'general_fact_entity_memory_complete': False, 'cards_newly_accepted': [], 'MVP_complete': False,
        'limits': ['Debug build on this Windows host; 30 IPC samples per metric.',
            'Three model-processed sources are functionality evidence, not an inference p95.',
            'Cold interruption is a default Root shutdown/reopen; prior actual process-tree recovery remains separate evidence.',
            'Whole ING-007/NTF-003 cards and the goal remain incomplete.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps({'frozen': str(OUT.relative_to(ROOT)), 'tests': test_counts, 'native_checks': len(native['checks']), 'newly_accepted_cards': []}))


if __name__ == '__main__':
    main()
