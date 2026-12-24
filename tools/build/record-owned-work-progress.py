"""Freeze real joined Imports workers and their separate resource control."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/owned-work'
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'
tests=clean('root-owned-final-tests.log');lint=clean('root-owned-final-clippy.log');actual_log=clean('root-owned-import-archival-actual.log');matrix_log=clean('root-owned-import-format-matrix.log');control_log=clean('root-profile-handle-control.log');current_log=clean('root-owned-current-job-actual.log')
for log in [tests,lint,actual_log,matrix_log,control_log,current_log]:
    assert 'test result: FAILED' not in log and 'error[' not in log and '\nerror:' not in log
assert 'Finished' in lint and 'test result: ok. 1 passed;' in actual_log
actual=json.loads((ROOT/'artifacts/root/owned-import-cancel.json').read_text(encoding='utf8'))
matrix=json.loads((ROOT/'artifacts/import/rust-matrix.json').read_text(encoding='utf8'))
current=json.loads((ROOT/'artifacts/import/current-job-progress.json').read_text(encoding='utf8'))
assert actual['round_count']==20 and len(actual['rounds'])==20
assert len(matrix['cases'])==27 and not matrix['failures']
identity='ING.import.v1:'+hashlib.sha256((ROOT/'specs/ingestion/import-runtime.json').read_bytes()).hexdigest()
assert matrix['parser_version']==identity and current['parser_identity']==identity
for row in actual['rounds']:
    assert row['parser_identity']==identity and row['broker_process_handle_signaled'] and row['worker_process_handle_signaled'] and row['durable_job_cancel_ack'] and not row['new_source_revision']
control=json.loads(re.search(r'ROOT_PROFILE_HANDLE_CONTROL (\{[^\n]+\})',control_log)[1])
metrics={k:v for k,v in actual.items() if k!='rounds'}
metrics['ordinary_test_executions']=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',tests)))
metrics['format_matrix_cases']=27
metrics['profile_control']=control
for name,log in [('tests.log',tests),('clippy.log',lint),('actual.log',actual_log),('format-matrix.log',matrix_log),('current-job.log',current_log),('profile-control.log',control_log),('original-worker-still-live-failure.log',clean('root-owned-import-first-actual.log')),('multi-profile-handle-growth-failure.log',clean('root-owned-import-final-actual.log')),('initial-scope-type-error.log',clean('root-work-check.log'))]:
    (OUT/name).write_text(log,encoding='utf8')
for name,data in [('actual.json',actual),('format-matrix.json',matrix),('current-job.json',current),('metrics.json',metrics)]:
    (OUT/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
paths=['crates/app-runtime/src/work_registry.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/work_registry.rs','crates/app-runtime/tests/import_jobs.rs','crates/app-runtime/tests/cases/owned_import.rs','crates/ingestion/src/importers.rs','crates/ingestion/src/import_worker_wait.rs','workers/import/broker.py','tools/build/freeze-import-runtime.py','specs/ingestion/import-runtime.json','specs/operations/owned-work.md','evals/modules/OPS/owned-work-progress.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
binary=re.search(r'\((target\\debug\\deps\\import_jobs-[a-f0-9]+\.exe)\)',actual_log)[1].replace('\\','/')
(OUT/'binary-provenance.json').write_text(json.dumps({'actual_binary':binary,'sha256':hashlib.sha256((ROOT/binary).read_bytes()).hexdigest(),'parser_identity':identity,'host_control_version':1,'scope':'actual Imports worker join, not all Root adapters'},indent=2)+'\n',encoding='utf8')
print(json.dumps({'metrics':metrics,'MVP_complete':False}))
