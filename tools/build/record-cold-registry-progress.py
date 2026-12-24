"""Freeze actual nine-owner lifecycle composition without ready-model claims."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/cold-registry'
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
tests=clean('cold-registry-final-tests.log');lint=clean('cold-registry-final-clippy.log');actual_log=clean('cold-registry-actual-voice.log')
for log in [tests,lint,actual_log]:
    assert 'test result: FAILED' not in log and 'error[' not in log and '\nerror:' not in log
assert 'Finished' in lint and 'test result: ok. 1 passed;' in actual_log
for name in ['all_nine_actual_cold_owners','all_module_portable_collection','an_actual_owner_without_lifecycle_authority','existing_voice_data_can_be_rechecked','cold_execution_metadata_is_cleanable']:
    assert name in tests
actual=json.loads((ROOT/'artifacts/identity/feedback-native.json').read_text(encoding='utf8'))
assert actual['actual_profile_reassessment']['reassessment_store_models_configured']==0
assert actual['actual_profile_reassessment']['sample_proofs']==3 and actual['new_inferences_during_controls_and_ten_replays']==0
metrics={'ordinary_test_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests))),'actual_registered_owners':9,'cold_graph_inference_models':0,'cold_graph_codex_status':'unavailable','portable_source_history_objects':4,'all_owners_nonempty_data_claim':False,'actual_voice_reassessment':actual['actual_profile_reassessment'],'default_desktop_switched':False}
for name,log in [('tests.log',tests),('clippy.log',lint),('actual-voice.log',actual_log),('initial-consumer-api-errors.log',clean('root-registry-first-consumer.log')),('initial-source-history-count-failure.log',clean('root-registry-consumer.log')),('voice-metadata-controls.log',clean('idn-metadata-new-case.log')),('execution-metadata-controls.log',clean('execution-metadata-cold-case.log'))]:
    (OUT/name).write_text(log,encoding='utf8')
for name,data in [('metrics.json',metrics),('actual.json',actual)]:
    (OUT/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
paths=['crates/app-runtime/src/lib.rs','crates/app-runtime/src/lifecycle_registry.rs','crates/app-runtime/tests/lifecycle_registry.rs','crates/identity/src/enrollment.rs','crates/identity/tests/cases/reassessment.rs','crates/identity/tests/cases/real_lifecycle.rs','crates/execution/src/run_state.rs','crates/execution/tests/cases/lifecycle.rs','specs/operations/lifecycle-registry.md','specs/identity/revisions-lifecycle.md','specs/execution/lifecycle.md','evals/modules/OPS/cold-registry-progress.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
binary=re.search(r'\((target\\debug\\deps\\enrollment-[a-f0-9]+\.exe)\)',actual_log)[1].replace('\\','/')
(OUT/'binary-provenance.json').write_text(json.dumps({'actual_binary':binary,'sha256':hashlib.sha256((ROOT/binary).read_bytes()).hexdigest(),'speaker_identity':actual['model_identity'],'metadata_store_models_configured':0,'quality_gate_pass_claim':False},indent=2)+'\n',encoding='utf8')
print(json.dumps({'metrics':metrics,'MVP_complete':False}))
