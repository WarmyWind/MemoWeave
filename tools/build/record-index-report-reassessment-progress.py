"""Freeze RET/RPT reassessment consumers, independent debug timing and native BGE."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]

def clean(name):
    lines = (ROOT / '.local' / name).read_text(encoding='utf8', errors='replace').splitlines()
    return '\n'.join(x for x in lines if 'LNK4099' not in x and 'linker stdout:' not in x) + '\n'

tests = clean('ret-rpt-final-tests.log')
lint = clean('ret-rpt-final-clippy.log')
ret_perf = clean('ret-reassessment-performance.log')
rpt_perf = clean('rpt-reassessment-performance.log')
native = clean('ret-reassessment-actual-bge.log')
for log in [tests, lint, ret_perf, rpt_perf, native]:
    assert 'test result: FAILED' not in log and 'error[' not in log and '\nerror:' not in log
assert 'Finished' in lint and 'test result: ok. 1 passed;' in native
for name in ['actual_reindex_withdraws_indexes', 'final_authority_loss_rolls_back', 'reindex_withdraws_old_body', 'lifecycle_authority_is_checked_at_final_report_commit']:
    assert name in tests
assert 'RET_BGE_REASSESS' in native and 'actual_embedding_jobs=4' in native
passed = sum(map(int, re.findall(r'test result: ok\. (\d+) passed;', tests)))
native_binary = re.search(r'\((target\\debug\\deps\\actual_pipeline-[a-f0-9]+\.exe)\)', native)[1].replace('\\', '/')
common = ['crates/app-runtime/src/schema.rs', 'crates/lifecycle/tests/actual_pipeline.rs', 'crates/lifecycle/tests/cases/retrieval_reassessment.rs']
paths = {
    'RET': common + ['crates/retrieval/src/lifecycle.rs', 'crates/retrieval/src/fulltext_lifecycle.rs', 'crates/retrieval/src/semantic_lifecycle.rs', 'specs/retrieval/lifecycle-cleanup.md', 'evals/modules/RET/reassessment-progress.md'],
    'RPT': common + ['crates/reporting/src/lifecycle.rs', 'crates/reporting/src/report_store.rs', 'crates/reporting/tests/fact_generation.rs', 'crates/reporting/tests/cases/reassessment.rs', 'specs/reporting/editing-lifecycle.md', 'evals/modules/RPT/reassessment-progress.md'],
}
result = {}
for module, perf, marker in [('RET', ret_perf, 'RET_REASSESS_PERF'), ('RPT', rpt_perf, 'RPT_REASSESS_PERF')]:
    out = ROOT / f'evals/modules/{module}/evidence-progress/reassessment'
    out.mkdir(parents=True, exist_ok=True)
    metrics = json.loads(re.search(marker + r' (\{[^\n]+\})', perf)[1])
    metrics['ordinary_test_executions_across_four_packages'] = passed
    result[module] = metrics
    for name, log in [('tests.log', tests), ('clippy.log', lint), ('performance.log', perf)]:
        (out / name).write_text(log, encoding='utf8')
    (out / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    (out / 'source-sha256.json').write_text(json.dumps({p: hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths[module]}, indent=2) + '\n', encoding='utf8')
ret_out = ROOT / 'evals/modules/RET/evidence-progress/reassessment'
(ret_out / 'actual-bge.log').write_text(native, encoding='utf8')
(ret_out / 'binary-provenance.json').write_text(json.dumps({'actual_binary': native_binary, 'sha256': hashlib.sha256((ROOT/native_binary).read_bytes()).hexdigest(), 'actual_embedding_jobs': 4, 'fixture_authority': True, 'source': 'hash-checked acquired public semantic corpus', 'fully_offline_app_claim': False}, indent=2) + '\n', encoding='utf8')
print(json.dumps({'metrics': result, 'MVP_complete': False}))
