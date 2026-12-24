"""Freeze real local UND->TSK native composition, source query limits and cancel."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-work';OUT.mkdir(parents=True,exist_ok=True)
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest();read=lambda p:json.loads((ROOT/p).read_text(encoding='utf8'))
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'sqlcipher_mlock' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'default-work-tests.log','actual.log':'default-work-actual-final.log','clippy.log':'default-work-clippy-final.log','native-build.log':'default-work-native-build.log','native.log':'default-work-native.log','native-regression.log':'default-work-native-regression.log','browser.log':'default-work-browser.log'}.items()}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '1 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log']
actual=read('artifacts/understanding/default-work.json');queries=read('artifacts/tasks/source-candidates.json');native=read('artifacts/desktop/work-analysis-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json')
assert actual['actual_local_qwen'] and actual['cancelled_parent_exited'] and actual['cold_candidates_without_model'] and actual['deleted_source_denied'] and [r['receipt']['candidates'] for r in actual['cases']]==[1,0,0,0]
for r in actual['cases']:assert r['actual_tasks_created']==0 and r['same_request_replayed'] and r['unknown_original_time']
assert len(queries)==2 and all(q['candidates']==202 and q['queries']==80 and q['source_query_p95_ms']<50 and q['withdrawal_denied'] for q in queries)
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name in ['default-work-test-exe-lock.log','default-work-positive-before-cancel.log','default-work-before-source-query.log']:(OUT/name).write_text(clean(name),encoding='utf8')
for name in ['default-work-positive-before-cancel.json','default-work-before-source-query.json']:shutil.copyfile(ROOT/'.local'/name,OUT/name)
for name,value in [('actual.json',actual),('source-queries.json',queries),('native.json',native),('native-regression.json',regression),('browser.json',browser)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['work-analysis-native-candidates.png','work-analysis-native-template.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/desktop_work.rs','crates/app-runtime/src/desktop_task_admission.rs','crates/app-runtime/src/desktop_modules.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_work.rs','crates/desktop-api/src/lib.rs','crates/tasks/src/upsert.rs','crates/tasks/tests/assignment.rs','crates/understanding/src/extraction.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/import/ImportTray.tsx','apps/windows/src/features/import/WorkAnalysis.tsx','apps/windows/src/features/import/import.css','evals/modules/UIW/work-analysis-native.cjs','specs/desktop-ui/ipc-allowlist.json','specs/operations/default-work-analysis.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test=ROOT/'target/debug/deps/desktop_work-87f0c1962b7f3735.exe';assert test.exists();(OUT/'binary-provenance.json').write_text(json.dumps({'native_sha256':native['binary_sha256'],'actual_test_executable':test.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(test)},indent=2)+'\n',encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_executions':3,'final_root_cases':4,'actual_current_tasks_created':0,'setup_sample_ms':actual['setup_ms'],'analysis_samples_ms':[r['elapsed_ms'] for r in actual['cases']],'cancel_sample_ms':actual['cancel_ms'],'source_query_samples':queries,'native_checks':6,'native_regression_checks':9,'browser_demo_checks':7,'native_metrics':native['metrics'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
