"""Freeze the short joint native perception load and stop classification evidence."""
from pathlib import Path
import hashlib,json,re,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-joint-perception';OUT.mkdir(parents=True,exist_ok=True)
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads((ROOT/p).read_text(encoding='utf8'))
def clean(p):return '\n'.join(line for line in (ROOT/'.local'/p).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
names=['tests.log','actual.log','clippy.log','native-build.log','native.log','native-regression.log'];logs={n:clean('default-joint-'+n) for n in names}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '1 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log']
actual=read('artifacts/perception/default-joint.json');native=read('artifacts/desktop/audio-capture-native.json');regression=read('artifacts/desktop/desktop-root-native.json');test_binary=read('artifacts/perception/default-joint-test-binary.json')
assert actual['actual_default_joint_capture'] and actual['duration_seconds']>=90 and len(actual['public_audio']['sources'])==14 and actual['cold_text_sources']>=10
assert actual['before_audio']['processing_failures']==actual['before_screen']['processing_failures']==actual['stopped_audio']['processing_failures']==0
assert actual['stored_native_audio_frames']<=actual['stopped_audio']['frames'] and actual['captured_not_stored_native_audio_frames']==actual['stopped_audio']['frames']-actual['stored_native_audio_frames']
assert test_binary['sha256']==sha(ROOT/test_binary['actual_test_executable'])
for value,n in [(native,5),(regression,9)]:
    assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
    assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name,value in [('actual.json',actual),('native.json',native),('native-regression.json',regression),('actual-test-binary.json',test_binary),('before-cancellation-classification.json',read('.local/default-joint-before-cancellation-classification.json')),('before-cancellation-binary.json',read('.local/default-joint-before-cancellation-binary.json'))]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
(OUT/'before-cancellation-classification.log').write_text(clean('default-joint-before-cancellation-classification.log'),encoding='utf8')
paths=['crates/app-runtime/src/desktop_audio.rs','crates/app-runtime/tests/desktop_perception.rs','tools/build/perception-public-player.py','specs/operations/default-joint-perception.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
metrics={k:v for k,v in actual.items() if k not in ['samples','public_audio','public_window']}
metrics.update({'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'native_audio_checks':5,'native_regression_checks':9,'note':'Stage-specific latency samples are defined by audio_metric_scope and screen_metric_scope. No joint RSS or full end-to-end SLA claim.'})
(OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps({k:v for k,v in metrics.items() if k not in ['before_audio','before_screen','stopped_audio','stopped_screen','limits']}))
