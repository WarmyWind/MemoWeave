"""Freeze actual default import controls and native process/picker provenance."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/native-import'
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'desktop-import-final-tests.log','actual.log':'desktop-import-actual-final.log','clippy.log':'desktop-import-final-clippy.log','native-build.log':'desktop-import-native-build.log','native.log':'desktop-import-native-final.log','native-regression.log':'desktop-import-native-regression.log','browser.log':'desktop-import-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s,k
assert 'Finished' in logs['clippy.log'] and '3 passed; 0 failed' in logs['actual.log']
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
native=json.loads((ROOT/'artifacts/desktop/desktop-import-native.json').read_text(encoding='utf8'));regression=json.loads((ROOT/'artifacts/desktop/desktop-root-native.json').read_text(encoding='utf8'));browser=json.loads((ROOT/'artifacts/desktop/shell-browser.json').read_text(encoding='utf8'))
for value,n in [(native,5),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
adoption=json.loads((ROOT/'artifacts/import/desktop-import-adoption.json').read_text(encoding='utf8'));cancel=json.loads((ROOT/'artifacts/import/desktop-import-cancel.json').read_text(encoding='utf8'));media=json.loads((ROOT/'artifacts/import/desktop-import-media-controls.json').read_text(encoding='utf8'))
assert len(adoption['rows'])==2 and len(cancel['rows'])==2 and all(r['broker_and_worker_exited_at_join'] and r['job_state']=='cancelled' for r in cancel['rows']) and len(media['rows'])==4
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors']
OUT.mkdir(parents=True,exist_ok=True)
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
for k,v in [('native.json',native),('native-regression.json',regression),('browser.json',browser),('adoption.json',adoption),('cancel.json',cancel),('media.json',media)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
for src,dst in [('desktop-import-native-first.log','initial-wrong-control.log'),('desktop-import-native-ninth.log','initial-caption-api-failure.log'),('native-import-first-check.log','initial-sdk-feature-check.log')]:(OUT/dst).write_text(clean(src),encoding='utf8')
for name in ['desktop-import-native-selected.png','desktop-import-native-parsed.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['Cargo.lock','crates/app-runtime/Cargo.toml','crates/desktop-api/src/lib.rs','crates/app-runtime/src/native_import.rs','crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_imports.rs','crates/app-runtime/tests/import_staging.rs','crates/app-runtime/tests/cases/default_import_cancel.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/settings/MemorySettingsPane.tsx','apps/windows/src/features/import/ImportTray.tsx','apps/windows/src/features/import/import.css','evals/modules/UIW/desktop-import-native.cjs','evals/modules/UIW/native-file-dialog.ps1','specs/operations/native-import.md','specs/desktop-ui/ipc-allowlist.json']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test_binary=ROOT/'target/debug/deps/desktop_imports-0f6b5a8924061e02.exe';assert test_binary.exists()
(OUT/'binary-provenance.json').write_text(json.dumps({'native_executable_sha256':native['binary_sha256'],'actual_test_executable':test_binary.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(test_binary),'parser_identity':adoption['parser_identity']},indent=2)+'\n',encoding='utf8')
ordinary=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log'])))
metrics={'ordinary_executions':ordinary,'actual_integration_tests':3,'native_import_checks':5,'native_regression_checks':9,'browser_demo_checks':7,'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
