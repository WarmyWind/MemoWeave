"""Archive already executed deadline checks without rerunning or changing OCR findings."""
from pathlib import Path
import hashlib, json, re, shutil

ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/task-deadline'

def read(p): return json.loads((ROOT/p).read_text(encoding='utf8'))
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()

def main():
    actual=read('artifacts/understanding/captured-work.json')
    native=read('artifacts/desktop/captured-work-native.json')
    binary=read('artifacts/understanding/task-deadline-test-binary.json')
    assert actual['invalid_due_no_write'] and actual['due_survives_actual_model_reanalysis'] and actual['cold_corrected_due']
    assert actual['corrected_due']['due_display']=='2026-11-18T15:00:00+08:00'
    assert actual['corrected_due']['due_confirmed']
    assert len(native['checks'])==7 and all(c['passed'] for c in native['checks']) and not native['page_errors']
    assert sha(ROOT/binary['path'])==binary['sha256']
    assert sha(ROOT/native['binary_file'])==native['binary_sha256']
    OUT.mkdir(parents=True,exist_ok=True)
    ordinary=0
    for name in ['tests','calendar','actual','clippy','frontend','native-build','native']:
        text=(ROOT/f'.local/task-deadline-{name}.log').read_text(encoding='utf8',errors='replace')
        assert 'test result: FAILED' not in text and '\nerror:' not in text and 'error[' not in text,name
        text='\n'.join(l for l in text.splitlines() if not any(v in l for v in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
        (OUT/f'{name}.log').write_text(text,encoding='utf8')
        if name=='tests': ordinary=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',text)))
    for name,obj in [('actual.json',actual),('native.json',native),('actual-test-binary.json',binary)]:
        (OUT/name).write_text(json.dumps(obj,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    shutil.copyfile(ROOT/'artifacts/desktop/captured-work-native-corrected-deadline.png',OUT/'corrected-deadline.png')
    metrics=dict(ordinary_executions=ordinary,calendar_tests=3,actual_root_tests=1,native_checks=7,due_change_ms=actual['due_change_ms'],native_due_change_ms=native['metrics']['deadline_correction_ms'],cold_corrected_due=True,invalid_due_no_write=True,actual_model_cannot_overwrite_user_due=True,ocr_quality_finding_still_open=True,MVP_complete=False)
    (OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
    print(json.dumps(metrics))

if __name__=='__main__': main()
