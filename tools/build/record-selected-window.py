"""Freeze default Pi selected-window integration without accepting AGT-004."""
from pathlib import Path
from datetime import datetime
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/AGT/evidence-progress/selected-window'
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def write(p,v):p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
def log(name,target):
    text=(ROOT/'.local'/name).read_text(encoding='utf-8')
    (OUT/target).write_text('\n'.join(l for l in text.splitlines() if len(l)<2000 and not any(s in l for s in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
    return text
def main():
    assert not OUT.exists(),'Frozen; use another increment.'
    report=ROOT/'artifacts/agent/selected-window/native.json'
    x=json.loads(report.read_text(encoding='utf-8'))
    assert len(x['checks'])==8 and all(c['passed'] for c in x['checks']) and x['errors']==[]
    assert x['actual_default_root'] and x['actual_pi_ai_codex_auth'] and x['local_ocr']
    assert x['actual_model']=='gpt-6.1-sol' and not x['memory_enabled']
    turn=x['metrics']['actual_turn'];assert turn['state']=='completed' and turn['tool_calls']==1
    assert '200' in turn['answer'] and 'FancyZones' in turn['answer']
    assert len(turn['citations'])==1 and turn['citations'][0]['id'].startswith('window:') and '200.00' in turn['citations'][0]['text']
    for k in ['unselected_peer_turn','opaque_overlay_turn']:
        t=x['metrics'][k];assert t['tool_calls']==1 and t['citations']==[] and '200.00' not in t['answer']
    binary=ROOT/x['binary_file'];assert sha(binary)==x['binary_sha256']
    OUT.mkdir(parents=True)
    shutil.copyfile(report,OUT/'native.json')
    for name in ['selected.png','actual-answer.png','withdrawn.png']:
        shutil.copyfile(ROOT/'artifacts/agent/selected-window'/name,OUT/name)
    tests=log('1117-pi-window-final-tests.log','rust-tests.log')
    rows=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored',tests)
    assert sum(int(r[0]) for r in rows)==150 and all(int(r[1])==0 for r in rows)
    assert sum(int(r[2]) for r in rows)==58
    assert 'Finished `dev` profile' in log('1117-pi-window-final-clippy.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-pi-window-settle-build.log','native-build.log')
    assert 'built in' in log('1117-pi-window-ui-build.log','frontend-build.log')
    native=log('1117-pi-window-native-reviewed.log','native-tests.log');assert native.count('PASS ')==8
    for source,target in {
        '1117-pi-window-check.log':'initial-missing-fallback-arm.log',
        '1117-pi-window-native.log':'initial-owner-window-assumption.log',
        '1117-pi-window-native-diagnostic.log':'initial-unclassified-window.log',
        '1117-pi-window-unknown-geometry.log':'initial-read-unknown.log',
        '1117-pi-window-above-geometry.log':'initial-above-geometry.log',
        '1117-pi-window-native-settle.log':'initial-opaque-coverage.log',
    }.items():log(source,target)
    failure=json.loads((ROOT/'.local/1117-pi-window-unowned-overlay-failure.json').read_text(encoding='utf-8'))
    write(OUT/'initial-unowned-overlay.json',failure)
    sources=[
        'crates/app-runtime/src/pi_windows.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/desktop-api/src/lib.rs',
        'crates/capture-screen-windows/src/native.rs','crates/capture-screen-windows/tests/native_identity.rs',
        'apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinWindowPicker.tsx','apps/windows/src/features/chat/BuiltinWindowPicker.css',
        'specs/desktop-ui/ipc-allowlist.json','specs/agent/selected-window.md',
        'evals/modules/AGT/selected-window-native.cjs','evals/modules/AGT/activate-owned-desktop.py',
        'evals/modules/AGT/describe-owned-visibility.py','tools/build/screen-public-window.py','tools/build/record-selected-window.py',
    ]
    write(OUT/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(OUT/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'AGT-004','actual_default_pi':True,
        'provider':'pi-ai/openai-codex','model':'gpt-6.1-sol','actual_local_OCR':True,
        'native_checks_passed':8,'rust_checks_passed':150,'rust_ignored_not_run':58,'strict_clippy_passed':True,
        'actual_model_tasks':3,'positive_observation_citations':1,'positive_tool_calls':1,
        'single_positive_task_ms':x['metrics']['single_task_elapsed_ms'],
        'memory_off_during_window_read':True,'native_external_window_consent_required':True,
        'foreign_foreground_and_nonzero_opaque_overlay_no_quotes':True,'withdraw_and_active_session_close_clear_scope':True,
        'binary_sha256':x['binary_sha256'],'worker_sha256':x['worker_sha256'],
        'public_source_sha256':x['public_source_sha256'],'composite_test_note_sha256':x['authored_and_public_note_sha256'],
        'whole_card_accepted':False,'MVP_complete':False,
        'limits':[
            'One MIT public specification with an explicitly authored BUDGET 200.00 prefix; no natural-work factuality claim.',
            'Owned test fixture is brought topmost, as in existing SCR pixel tests, to avoid the desktop client unowned overlay. Production does not promote arbitrary windows to topmost or ignore unknown coverage.',
            'Single full task includes network inference, activation, WGC/local OCR, tool return and model answer; not inference p95 or a desktop throughput SLA.',
            'Opaque overlay and unselected foreground each caused one actual model tool call with zero quotes; unknown/real occlusion remains closed.',
            'Old model history/citations clear on UI withdrawal and closing an actively selected session. Native IPC controls are explicit test inputs.',
            'Window text uses temporary RAM ownership, with no SourceStore/RET publication. Additional file/original-text tools, computer/browser actions and high-impact matrix remain.',
            'DPI context restoration is checked on real Windows calls; DWM invalid rectangles fall back to Win32, only confirmed zero-area windows are skipped.'
        ]})
    print(json.dumps({'frozen':str(OUT.relative_to(ROOT)),'native':8,'rust':150,'whole_card_accepted':False}))
if __name__=='__main__':main()
