"""Freeze default local OCR wiring; this does not accept automatic work understanding."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-image-text';OUT.mkdir(parents=True,exist_ok=True)
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'sqlcipher_mlock' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'default-ocr-final-tests.log','actual-root.log':'default-ocr-actual.log','clippy.log':'default-ocr-final-clippy.log','native-build.log':'default-ocr-native-build.log','native.log':'default-ocr-native.log','native-regression.log':'default-ocr-native-regression.log','browser.log':'default-ocr-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s,k
assert '1 passed; 0 failed' in logs['actual-root.log'] and 'Finished' in logs['clippy.log']
read=lambda p:json.loads((ROOT/p).read_text(encoding='utf8'));sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
native=read('artifacts/desktop/image-text-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');actual=read('artifacts/import/default-image-text.json')
for value,n in [(native,4),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
assert actual['actual_local_ocr'] and actual['long_term_ocr_cold_reopen'] and actual['understanding_still_pending'] and all(c['truth_marker_found'] and c['retained_input_rows']==0 and c['closed'] for c in actual['cases'])
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
for k,v in [('actual-root.json',actual),('native.json',native),('native-regression.json',regression),('browser.json',browser)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['image-text-native-temporary.png','image-text-native-long-term.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/tests/desktop_image_text.rs','crates/app-runtime/tests/desktop_imports.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/import/ImportTray.tsx','evals/modules/UIW/image-text-native.cjs','specs/operations/default-image-text.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test=ROOT/'target/debug/deps/desktop_image_text-fc2e0494bc722adb.exe';assert test.exists();(OUT/'binary-provenance.json').write_text(json.dumps({'native_sha256':native['binary_sha256'],'actual_test_executable':test.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(test)},indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_cases':3,'native_checks':4,'native_regression_checks':9,'browser_demo_checks':7,'r1_case_sample_ms':[c['elapsed_ms'] for c in actual['cases']],**native['metrics'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
