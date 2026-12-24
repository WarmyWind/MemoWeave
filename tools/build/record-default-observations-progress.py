"""Freeze current capture-to-UND and native observation-reader evidence."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-observations';OUT.mkdir(parents=True,exist_ok=True)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads((ROOT/p).read_text(encoding='utf8'))
def clean(p):return '\n'.join(line for line in (ROOT/'.local'/p).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names=['tests.log','screen.log','audio.log','joint.log','clippy.log','native-build.log','native.log','native-regression.log','browser.log'];logs={n:clean('default-observations-'+n) for n in names}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '1 passed; 0 failed' in logs['screen.log'] and '2 passed; 0 failed' in logs['audio.log'] and '1 passed; 0 failed' in logs['joint.log'] and 'Finished' in logs['clippy.log']
screen=read('artifacts/screen/default-capture.json');audio=read('artifacts/audio/default-capture.json');joint=read('artifacts/perception/default-joint.json');observed=read('artifacts/perception/default-joint-observed.json');native=read('artifacts/desktop/screen-capture-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');binaries=read('artifacts/perception/default-observations-test-binaries.json')
assert screen['actual_und_observations'] and audio['actual_und_observations'] and joint['duration_seconds']>=90
for value in binaries.values():assert value['sha256']==sha(ROOT/value['path'])
for value,n in [(native,7),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
jobs=[]
for spec,state,result in observed['jobs']:
    spec=json.loads(spec)
    if state=='succeeded':
        result=json.loads(result);assert 'observations' in result
        if spec['kind']=='scr.visible.process':assert result['observations']['observed_units']==1 and result['observations']['skipped_units']==0
        jobs.append({'kind':spec['kind'],'observations':result['observations']})
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name,value in [('screen.json',screen),('audio.json',audio),('joint.json',joint),('observed-job-receipts.json',jobs),('native.json',native),('native-regression.json',regression),('browser.json',browser),('test-binaries.json',binaries)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['placeholder-thread-test.log','native-first-episode-assumption.log','joint-before-viewport-unit.log','old-extension-count.log']:(OUT/name).write_text(clean('default-observations-'+name),encoding='utf8')
shutil.copyfile(ROOT/'.local/default-observations-before-viewport.png',OUT/'before-viewport-unit.png')
for name in ['screen-observations-native-text.png','screen-observations-native-disabled.png','screen-capture-resources.json','screen-capture-resources.jsonl']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/desktop_observations.rs','crates/app-runtime/src/desktop_root_observations.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/src/desktop_audio.rs','crates/app-runtime/src/desktop_audio_processing.rs','crates/app-runtime/src/desktop_screen.rs','crates/app-runtime/src/desktop_screen_processing.rs','crates/app-runtime/src/desktop_import_index.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/tests/desktop_audio.rs','crates/app-runtime/tests/desktop_screen.rs','crates/app-runtime/tests/desktop_perception.rs','crates/understanding/src/work_threads.rs','crates/understanding/tests/episodes.rs','crates/ingestion/src/import_media.rs','crates/ingestion/src/source_catalog.rs','crates/capture-screen-windows/src/text_parser.rs','crates/capture-screen-windows/src/text_parser_tests.rs','crates/desktop-api/src/lib.rs','apps/windows/src/main.tsx','apps/windows/src/bridge.ts','apps/windows/src/features/timeline/ObservationPane.tsx','apps/windows/src/features/timeline/reader.css','evals/modules/UIW/screen-capture-native.cjs','specs/operations/default-observations.md','specs/desktop-ui/ipc-allowlist.json','specs/screen/README.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_tests':4,'native_checks':7,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'joint_duration_seconds':joint['duration_seconds'],'joint_job_states':joint['job_states'],'joint_cold_text_sources':joint['cold_text_sources'],'joint_audio_vad_asr_p95_ms':joint['audio_processing_p95_ms'],'joint_post_ingestion_screen_p95_ms':joint['screen_processing_p95_ms'],'joint_captured_not_stored_native_audio_frames':joint['captured_not_stored_native_audio_frames'],'screen_observations_per_successful_frame':1,'MVP_complete':False,'limits':'Raw observations and anonymous unbound work threads only. Stage latency scopes match the joint-load spec; short debug replays do not establish natural work quality or full coverage.'}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py'),'--check-registry-source'],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
