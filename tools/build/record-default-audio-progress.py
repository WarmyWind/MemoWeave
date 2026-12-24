"""Freeze actual default continuous-audio composition evidence for this phase only."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/default-audio'
OUT.mkdir(parents=True,exist_ok=True)
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def clean(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names={name:f'default-audio-{name}' for name in ['tests.log','actual.log','controls.log','clippy.log','native-build.log','native.log','native-regression.log','browser.log']}
logs={name:clean(path) for name,path in names.items()}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '2 passed; 0 failed' in logs['actual.log'] and 'unique_streams=20' in logs['controls.log'] and 'Finished' in logs['clippy.log']
actual=read('artifacts/audio/default-capture.json')
native=read('artifacts/desktop/audio-capture-native.json')
regression=read('artifacts/desktop/desktop-root-native.json')
browser=read('artifacts/desktop/shell-browser.json')
test_binary=read('artifacts/audio/default-capture-test-binary.json')
assert test_binary['sha256']==sha(ROOT/test_binary['actual_test_executable'])
for key in ['actual_default_root','actual_local_vad_asr','actual_process_list_refreshed','actual_wasapi','cold_sources_without_models','last_sequence_stable_after_ack','memory_off_on_does_not_restart']:assert actual[key],key
assert not actual['microphone_opened'] and not actual['system_mix_opened']
assert actual['observed']['stored_chunks']>=2 and actual['observed']['recognized_units']>=2 and not actual['observed']['processing_failures']
for value,n in [(native,5),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name,value in [('actual.json',actual),('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-test-binary.json',test_binary)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['audio-capture-native-recording.png','audio-capture-native-stopped.png','audio-capture-resources.json','audio-capture-resources.jsonl']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
for target,source in {'initial-job-fingerprint-rejected.log':'default-audio-initial-no-transcript.log','unexpected-source-denial.log':'default-audio-receipt-time-rejection.log','policy-refresh-before-batch.log':'default-audio-policy-refresh-before-batch.log','batch-scope-test-before-correction.log':'default-audio-batch-scope-test-before-correction.log'}.items():(OUT/target).write_text(clean(source),encoding='utf8')
(OUT/'native-list-before-wait-summary.json').write_text(json.dumps({'failure':'Harness read source options before the asynchronous refresh completed. The later DOM included the actual public player.','resolution':'Wait for the exact public-player PID option before choosing it.','full_private_dom_committed':False,'stopped_screenshot':'Wait for both actual native receipt and rendered stopped state; the earlier screenshot still showed cleanup pending.'},indent=2)+'\n',encoding='utf8')
paths=['Cargo.lock','crates/app-runtime/Cargo.toml','crates/app-runtime/src/desktop_audio.rs','crates/app-runtime/src/desktop_audio_processing.rs','crates/app-runtime/src/desktop_capture_admission.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/desktop_import_speech.rs','crates/app-runtime/src/desktop_import_index.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_audio.rs','crates/app-runtime/tests/desktop_settings.rs','crates/capture-audio-windows/src/native.rs','crates/capture-audio-windows/src/lifecycle.rs','crates/capture-audio-windows/src/ingest.rs','crates/capture-audio-windows/tests/lifecycle.rs','crates/capture-audio-windows/tests/ingestion.rs','crates/policy/src/snapshots.rs','crates/policy/tests/persistence.rs','crates/desktop-api/src/lib.rs','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src/features/settings/AudioSettingsPane.tsx','evals/modules/UIW/audio-capture-native.cjs','specs/desktop-ui/ipc-allowlist.json','specs/operations/default-audio-capture.md','tools/build/sample-owned-process-tree.py']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_tests':2,'actual_policy_refreshes':20,'actual_pause_revoke_streams':20,'stop_including_20ms_stability_max_us':int(re.search(r'stop_including_20ms_stability_max_us=(\d+)',logs['controls.log'])[1]),'root_stop_ms':actual['stop_ms'],'root_memory_restriction_ms':actual['restriction_ms'],'root_active_drop_ms':actual['active_capture_drop_ms'],'native_checks':5,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'inclusive_application_resources':native['resources'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout
assert not json.loads(boundary)['errors']
(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
print(json.dumps(metrics))
