"""Freeze actual proof checks and native CAM controls separately from quality."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/IDN/evidence-progress/reassessment'
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
tests=clean('idn-reassessment-all-tests.log')+clean('idn-reassessment-final-tests.log')
lint=clean('idn-reassessment-clippy-final.log')
perf=clean('idn-reassessment-performance-final.log')
actual_log=clean('idn-reassessment-actual-final.log')
for log in [tests,lint,perf,actual_log]:
    assert 'test result: FAILED' not in log and 'error[' not in log and '\nerror:' not in log
assert 'Finished' in lint and 'test result: ok. 1 passed;' in actual_log
for name in ['actual_current_manual_identity_and_feature_proofs','stale_consent_is_actually_rechecked','final_authority_loss_cannot_record','run_only_reassessment_and_mismatched_source_graph']:
    assert name in tests
actual=json.loads((ROOT/'artifacts/identity/feedback-native.json').read_text(encoding='utf8'))
assert actual['actual_profile_reassessment']['profiles_usable']==1 and actual['actual_profile_reassessment']['sample_proofs']==3
assert actual['new_inferences_during_controls_and_ten_replays']==0
metrics=json.loads(re.search(r'IDN_REASSESS_PERF (\{[^\n]+\})',perf)[1])
metrics['ordinary_test_executions']=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
for name,log in [('tests.log',tests),('clippy.log',lint),('performance.log',perf),('actual.log',actual_log),('initial-no-new-dependency-error.log',clean('idn-reassessment-first.log')),('initial-cluster-constructor-test-error.log',clean('idn-reassessment-tests.log')),('initial-strict-style-failures.log',clean('idn-reassessment-clippy.log'))]:
    (OUT/name).write_text(log,encoding='utf8')
for name,data in [('metrics.json',metrics),('actual.json',actual)]:
    (OUT/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
paths=['crates/identity/src/lifecycle.rs','crates/identity/src/revisions.rs','crates/identity/tests/enrollment.rs','crates/identity/tests/cases/revisions.rs','crates/identity/tests/cases/reassessment.rs','crates/identity/tests/cases/real_lifecycle.rs','crates/app-runtime/src/schema.rs','specs/identity/revisions-lifecycle.md','evals/modules/IDN/reassessment-progress.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
binary=re.search(r'\((target\\debug\\deps\\enrollment-[a-f0-9]+\.exe)\)',actual_log)[1].replace('\\','/')
(OUT/'binary-provenance.json').write_text(json.dumps({'actual_binary':binary,'sha256':hashlib.sha256((ROOT/binary).read_bytes()).hexdigest(),'speaker_model_identity':actual['model_identity'],'quality_gate_pass_claim':False,'inferences_before_controls':6,'new_inferences_during_controls':0},indent=2)+'\n',encoding='utf8')
print(json.dumps({'metrics':metrics,'actual_profile_reassessment':actual['actual_profile_reassessment'],'IDN_003_accepted':False,'MVP_complete':False}))
