"""Freeze local R1 import/exit evidence; question and Agent binding stay false."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/temporary-import'
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'temporary-import-final-tests.log','actual.log':'temporary-import-actual-final.log','scope-controls.log':'temporary-import-scope-controls.log','clippy.log':'temporary-import-final-clippy.log','native-build.log':'temporary-import-native-build.log','native.log':'temporary-import-native-final.log','native-regression.log':'temporary-import-native-regression.log','browser.log':'temporary-import-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s,k
assert '5 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log']
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
native=json.loads((ROOT/'artifacts/desktop/desktop-import-native.json').read_text(encoding='utf8'));regression=json.loads((ROOT/'artifacts/desktop/desktop-root-native.json').read_text(encoding='utf8'));browser=json.loads((ROOT/'artifacts/desktop/shell-browser.json').read_text(encoding='utf8'))
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
r1=json.loads((ROOT/'artifacts/import/temporary-import.json').read_text(encoding='utf8'));close=json.loads((ROOT/'artifacts/import/temporary-import-cancel.json').read_text(encoding='utf8'))
assert r1['persistent_content_jobs_retention_rows']==0 and r1['cold_reopen_cannot_read'] and r1['owner_drop_closed_remaining_run'] and not r1['question_or_Agent_attachment_complete'] and close['broker_and_worker_exited_at_join'] and close['first_close_pending']
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors']
OUT.mkdir(parents=True,exist_ok=True)
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
for k,v in [('native.json',native),('native-regression.json',regression),('browser.json',browser),('r1.json',r1),('close.json',close)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
for name in ['desktop-import-native-temporary.png','desktop-import-native-parsed.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/lifecycle/src/temporary_scope.rs','crates/app-runtime/src/temporary_runs.rs','crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/desktop_modules.rs','crates/app-runtime/src/lifecycle_registry.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_imports.rs','crates/app-runtime/tests/cases/temporary_import.rs','crates/app-runtime/tests/cases/default_import_cancel.rs','crates/app-runtime/tests/lifecycle_registry.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/import/ImportTray.tsx','evals/modules/UIW/desktop-import-native.cjs','specs/operations/temporary-import.md','specs/desktop-ui/ipc-allowlist.json']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test=ROOT/'target/debug/deps/desktop_imports-0f6b5a8924061e02.exe';assert test.exists()
(OUT/'binary-provenance.json').write_text(json.dumps({'native_executable_sha256':native['binary_sha256'],'actual_test_executable':test.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(test)},indent=2)+'\n',encoding='utf8')
ordinary=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log'])))
metrics={'ordinary_executions':ordinary,'actual_tests':5,'extra_scope_controls':1,'native_import_checks':6,'native_regression_checks':9,'browser_demo_checks':7,'r1_elapsed_sample_ms':r1['elapsed_ms'],'controlled_close_sample_ms':close['elapsed_including_controlled_500ms_wait_ms'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
