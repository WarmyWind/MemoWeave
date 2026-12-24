"""Freeze default WGC/OCR and shared job-owner evidence for this phase only."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-screen';OUT.mkdir(parents=True,exist_ok=True)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads((ROOT/p).read_text(encoding='utf8'))
def clean(p):return '\n'.join(line for line in (ROOT/'.local'/p).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names=['tests.log','boundary-tests.log','actual.log','clippy.log','native-build.log','native.log','native-regression.log','browser.log']
logs={n:clean('default-screen-'+n) for n in names}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '1 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log'] and 'exact_claim_preserves' in logs['tests.log'] and 'native_choice_refresh' in logs['tests.log']
actual=read('artifacts/screen/default-capture.json');native=read('artifacts/desktop/screen-capture-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');test_binary=read('artifacts/screen/default-capture-test-binary.json')
assert sha(ROOT/test_binary['actual_test_executable'])==test_binary['sha256']
for k in ['actual_default_root','actual_local_ocr','actual_wgc','cold_text_without_models','focus_loss_stops_new_frames','memory_off_on_no_reopen','minimized_waits','no_microphone_or_audio','offscreen_canary_absent','ordinary_pixels_deleted']:assert actual[k],k
assert actual['last_completed_capture']['parsed_frames']>=3 and not actual['last_completed_capture']['processing_failures'] and not actual['final']['input_stopped']
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
assert native['worker_sha256']==sha(ROOT/native['worker_file'])==sha(ROOT/'target/debug/screen-worker.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name,value in [('actual.json',actual),('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-test-binary.json',test_binary)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['screen-capture-native-recording.png','screen-capture-native-stopped.png','screen-capture-resources.json','screen-capture-resources.jsonl']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
for name in ['build-memory-exhausted.log','fixture-base-python-rejected.log','next-revision-rejected.log','native-launcher-pid-rejected.log']:
    value=clean('default-screen-'+name)
    if name=='build-memory-exhausted.log':value='\n'.join(line for line in value.splitlines() if '--crate-name' not in line and '--extern ' not in line)[:18000]+'\n'
    (OUT/name).write_text(value,encoding='utf8')
paths=['Cargo.lock','crates/app-runtime/Cargo.toml','crates/app-runtime/src/desktop_screen.rs','crates/app-runtime/src/desktop_screen_processing.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_capture_admission.rs','crates/app-runtime/src/desktop_audio_processing.rs','crates/app-runtime/src/desktop_semantic.rs','crates/app-runtime/src/desktop_work.rs','crates/app-runtime/tests/desktop_screen.rs','crates/job-runtime/src/scheduler.rs','crates/job-runtime/tests/scheduler.rs','crates/capture-screen-windows/src/native.rs','crates/capture-screen-windows/tests/native_identity.rs','crates/desktop-api/src/lib.rs','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src/features/settings/ScreenSettingsPane.tsx','specs/desktop-ui/ipc-allowlist.json','specs/operations/default-screen-capture.md','evals/modules/UIW/screen-capture-native.cjs','tools/build/screen-public-window.py','tools/build/sample-owned-process-tree.py']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
count=lambda n:sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs[n])))
metrics={'ordinary_executions':count('tests.log')+count('boundary-tests.log'),'broad_executions':count('tests.log'),'final_focused_executions':count('boundary-tests.log'),'actual_root_final_tests':1,'completed_observations':actual['last_completed_capture']['parsed_frames'],'root_first_frame_text_ms':actual['first_frame_text_ms'],'root_stop_ms':actual['stop_ms'],'root_memory_restriction_ms':actual['restriction_ms'],'root_active_drop_ms':actual['drop_ms'],'native_checks':6,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'inclusive_application_resources':native['resources'],'performance_scope':'Short debug runs on a shared workstation; cold first OCR, not a joint long-duration SLA or isolated engine p95.','MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py'),'--check-registry-source'],capture_output=True,encoding='utf8',check=True).stdout
assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
