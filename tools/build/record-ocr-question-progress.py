"""Freeze lossless OCR context packing and the actual screenshot question."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/ocr-question';OUT.mkdir(parents=True,exist_ok=True)
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'sqlcipher_mlock' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'ocr-question-tests.log','actual-question.log':'ocr-question-actual.log','root-media.log':'ocr-projection-root-regression.log','import-matrix.log':'ocr-projection-import-matrix.log','clippy.log':'ocr-question-clippy.log','native-build.log':'ocr-question-native-build.log','native.log':'ocr-question-native.log','native-regression.log':'ocr-question-native-regression.log','browser.log':'ocr-question-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s,k
assert '1 passed; 0 failed' in logs['actual-question.log'] and 'Finished' in logs['clippy.log']
read=lambda p:json.loads((ROOT/p).read_text(encoding='utf8'));sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
native=read('artifacts/desktop/image-text-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');actual=read('artifacts/import/ocr-question.json');media=read('artifacts/import/default-image-text.json');matrix=read('artifacts/import/rust-matrix.json')
for value,n in [(native,4),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
assert actual['actual_local_ocr'] and actual['actual_current_codex'] and actual['closed'] and actual['memory_off'] and actual['ocr_units']==26
assert len(matrix['cases'])==27 and not matrix['failures'] and media['long_term_ocr_cold_reopen']
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
(OUT/'original-budget-rejection.log').write_text(clean('ocr-question-original-budget-rejection.log'),encoding='utf8')
for k,v in [('actual-question.json',actual),('root-media.json',media),('import-matrix.json',matrix),('native.json',native),('native-regression.json',regression),('browser.json',browser)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
shutil.copyfile(ROOT/'artifacts/desktop/image-text-native-temporary.png',OUT/'image-text-native-temporary.png')
paths=['crates/ingestion/src/import_media.rs','crates/ingestion/tests/importers.rs','crates/retrieval/src/context_builder.rs','crates/app-runtime/src/desktop_question_inputs.rs','crates/app-runtime/tests/desktop_image_text.rs','specs/ingestion/image-text-projection.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test=ROOT/'target/debug/deps/desktop_image_text-fc2e0494bc722adb.exe';(OUT/'binary-provenance.json').write_text(json.dumps({'native_sha256':native['binary_sha256'],'actual_test_executable':test.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(test)},indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_screenshot_question':1,'actual_root_media_operations':3,'actual_format_matrix_cases':27,'native_checks':4,'native_regression_checks':9,'browser_demo_checks':7,'screenshot_ocr_lines':25,'screenshot_source_units_including_projection':26,'actual_question_sample_ms':actual['elapsed_ms'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
