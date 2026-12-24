"""Freeze this phase's actual native user review and TSK evidence."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-task-review';OUT.mkdir(parents=True,exist_ok=True)
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def clean(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names={'tests.log':'default-task-review-tests.log','boundary-tests.log':'default-task-review-boundary-tests.log','actual.log':'default-task-review-actual.log','clippy.log':'default-task-review-clippy.log','native-build.log':'default-task-review-native-build.log','native.log':'default-task-review-native.log','native-regression.log':'default-task-review-native-regression.log','browser.log':'default-task-review-browser.log'}
logs={name:clean(path) for name,path in names.items()}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '1 passed; 0 failed' in logs['actual.log'] and '6 passed; 0 failed' in logs['boundary-tests.log'] and 'Finished' in logs['clippy.log']
actual=read('artifacts/tasks/default-task-review.json');native=read('artifacts/desktop/task-review-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');test_binary=read('artifacts/tasks/default-task-review-test-binary.json')
for key in ['actual_default_root','actual_local_qwen','actual_user_correction_sources','stale_preview_denied','stale_task_revision_denied_without_write','cold_without_model','dismissed_stays_hidden','deleted_source_removed_task','no_agent_grants']:assert actual[key],key
assert actual['queue_queries']==60 and len(actual['controls'])==5
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name in ['default-task-review-initial.log','default-task-review-label-encoding.log']:(OUT/name).write_text(clean(name),encoding='utf8')
for name in ['default-task-review-before-timeline-refresh.log']:(OUT/name).write_text(clean(name),encoding='utf8')
shutil.copyfile(ROOT/'.local/default-task-review-before-timeline-refresh.json',OUT/'before-timeline-refresh.json');shutil.copyfile(ROOT/'.local/default-task-review-before-timeline-refresh.png',OUT/'before-timeline-refresh.png')
shutil.copyfile(ROOT/'.local/default-task-review-initial.json',OUT/'initial-actual.json');shutil.copyfile(ROOT/'.local/default-task-review-label-encoding.png',OUT/'initial-label-encoding.png')
for name,value in [('actual.json',actual),('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-test-binary.json',test_binary)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['task-review-native-preview.png','task-review-native-pending.png','task-review-native-completed.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/tasks/src/candidate_review.rs','crates/tasks/src/assignment.rs','crates/tasks/src/upsert.rs','crates/tasks/src/task_lifecycle.rs','crates/tasks/tests/assignment.rs','crates/tasks/tests/cases/candidate_review.rs','crates/app-runtime/src/desktop_root_tasks.rs','crates/app-runtime/src/native_user_input.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_tasks.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/timeline/useTimeline.ts','apps/windows/src/features/import/WorkAnalysis.tsx','apps/windows/src/features/tasks/TaskQueuePane.tsx','apps/windows/src/features/tasks/tasks.css','evals/modules/UIW/task-review-native.cjs','specs/desktop-ui/ipc-allowlist.json','specs/tasks/candidate-review.md','specs/operations/default-task-review.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
count=lambda name:sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs[name])))
metrics={'ordinary_executions':count('tests.log')+count('boundary-tests.log'),'broad_executions':count('tests.log'),'final_focused_executions':count('boundary-tests.log'),'actual_root_executions':2,'final_confirmation_ms':actual['confirm_ms'],'queue_queries':actual['queue_queries'],'queue_p50_ms':actual['queue_p50_ms'],'queue_p95_ms':actual['queue_p95_ms'],'control_samples_ms':[c['elapsed_ms'] for c in actual['controls']],'native_checks':6,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
