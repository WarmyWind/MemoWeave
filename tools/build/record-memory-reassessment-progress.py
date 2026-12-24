"""Freeze actual native MEM proof evaluation, not a new model-quality claim."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/MEM/evidence-progress/reassessment'
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
tests=clean('mem-reassessment-all-tests.log')
lint=clean('mem-reassessment-clippy.log')
perf=clean('mem-reassessment-performance.log')
for log in [tests,lint,perf]:
    assert 'test result: FAILED' not in log and 'error[' not in log and '\nerror:' not in log
assert 'Finished' in lint
for name in ['current_native_confirmation_and_scoped_rule','stale_dependency_withdraws_whole_current_revision','actual_ing_transitive_dependency_is_rechecked','reassessment_final_authority_loss']:
    assert name in tests
metrics=json.loads(re.search(r'MEM_REASSESS_PERF (\{[^\n]+\})',perf)[1])
assert metrics['native_business_rows_changed']==0 and metrics['native_claims']==100
metrics['ordinary_test_executions']=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
for name,log in [('tests.log',tests),('clippy.log',lint),('performance.log',perf),('initial-test-borrow-error.log',clean('mem-reassessment-final-provider.log')),('provider-controls.log',clean('mem-reassessment-final-provider-2.log'))]:
    (OUT/name).write_text(log,encoding='utf8')
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
paths=['crates/memory/src/reassessment.rs','crates/memory/src/lifecycle.rs','crates/memory/src/lifecycle_cleanup.rs','crates/memory/src/repository.rs','crates/memory/src/scan.rs','crates/memory/tests/lifecycle_cleanup.rs','crates/memory/tests/cases/reassessment.rs','crates/app-runtime/src/schema.rs','specs/memory/lifecycle-cleanup.md','evals/modules/MEM/reassessment-progress.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
print(json.dumps({'metrics':metrics,'native_user_history_rewritten':False,'MVP_complete':False}))
