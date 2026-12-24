"""Freeze captured-source task-analysis functionality and the separate OCR error."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/captured-work';OUT.mkdir(parents=True,exist_ok=True)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads((ROOT/p).read_text(encoding='utf8'))
def clean(p):return '\n'.join(line for line in (ROOT/'.local'/p).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names=['tests.log','actual.log','clippy.log','native-build.log','native.log','native-regression.log','browser.log'];logs={n:clean('captured-work-'+n) for n in names}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
actual=read('artifacts/understanding/captured-work.json');native=read('artifacts/desktop/captured-work-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');binary=read('artifacts/understanding/captured-work-test-binary.json');finding=read('.local/captured-work-date-finding/finding.json')
assert actual['actual_wgc_ocr_qwen_tsk'] and actual['cold_same_task'] and actual['stale_revision_no_write'] and actual['no_agent_or_cloud'] and not actual['audio_candidates']
assert len(actual['candidates'])==len(actual['tasks_after_human_confirmation'])==1 and actual['not_natural_assignment']
assert sha(ROOT/binary['path'])==binary['sha256']
for value,n in [(native,5),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name,value in [('actual.json',actual),('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-test-binary.json',binary),('date-finding.json',finding)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
(OUT/'first-audio-source-silent.log').write_text(clean('captured-work-first-audio-source-silent.log'),encoding='utf8')
for name in ['captured-work-native-candidate.png','captured-work-native-preview.png','captured-work-native-task.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
shutil.copyfile(ROOT/'.local/captured-work-date-finding/native-task.png',OUT/'date-error-native-task.png');assert sha(OUT/'date-error-native-task.png')==finding['screenshot_sha256']
paths=['crates/app-runtime/src/desktop_work.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/tests/captured_work.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/import/WorkAnalysis.tsx','apps/windows/src/features/import/ImportTray.tsx','apps/windows/src/features/timeline/ObservationPane.tsx','specs/desktop-ui/ipc-allowlist.json','tools/build/screen-public-window.py','evals/modules/UIW/captured-work-native.cjs','specs/operations/captured-work-analysis.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_tests':1,'functional_cases':['authored real-window capture/analysis/explicit task confirmation','public real process audio negative','stale source revision no write','cold task identity'],'setup_ms':actual['setup_ms'],'window_analysis_ms':actual['analysis_ms'],'audio_analysis_ms':actual['audio_analysis_ms'],'native_checks':5,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'date_quality_passed':False,'date_finding':'Authored afternoon three oclock read as two in native OCR; not repaired in the fixture.','MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
