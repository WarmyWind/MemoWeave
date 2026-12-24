"""One-use actual OLE drop and current-binary chat regression evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/UIW/evidence/native-drop'
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p,v):p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
def main():
    assert not FINAL.exists(),'Do not overwrite frozen evidence.'
    native_dir=ROOT/'artifacts/uiw/native-drop';reading_dir=ROOT/'artifacts/uiw/chat-progress'
    native=read(native_dir/'native.json');reading=read(reading_dir/'native.json');m=native['metrics'];r=reading['metrics']
    assert len(native['checks'])==6 and not native['errors'] and all(c['passed'] for c in native['checks'])
    assert len(reading['checks'])==9 and not reading['errors'] and all(c['passed'] for c in reading['checks'])
    assert native['actual_native_OLE_not_DOM_drop'] and native['provider']=='pi-ai/openai-codex' and native['model']=='gpt-6.1-sol'
    assert native['binary_sha256']==reading['binary_sha256']==sha(ROOT/'target/debug/memoweave-desktop.exe')==sha(ROOT/native['binary_file'])==sha(ROOT/reading['binary_file'])
    assert len(m['OLE'])==4 and all(o['actual_windows_OLE_CF_HDROP'] and o['effect']=='Copy' for o in m['OLE'])
    assert m['pending_R1'] and m['no_IPC_path_grant'] and m['minimum_960_640_confirmation_hit_test'] and m['mixed_delivery_atomic']
    assert '476.58' in m['R1_turn']['answer'] and all(v in m['R2_turn']['answer'] for v in ['476.58','597.69'])
    assert len(m['R2_batches'])==2 and len(m['R2_documents'])==2
    reopened=read(native_dir/'actual-root-reopen.json');assert len(reopened['verified_originals'])==2 and reopened['exports_created']==reopened['pending_OS_deliveries_restored']==0
    assert r['stop_in_viewport_during_approval'] and r['minimum_layout_960_640_stop_visible'] and r['minimum_stop_actual_click_hits']
    assert r['final_UI_answer_and_notification_completed'] and r['final_UI_no_stop_or_thinking']
    steps=r['completed_turn']['steps'];assert sum(s['tool']=='read_session_document' and s['state']=='completed' for s in steps)==20
    assert len(steps)==22 and all(s['state']=='completed' for s in steps)
    assert r['cancelled_turn']['state']=='cancelled' and r['failed_partial_turn']['state']=='failed' and r['failed_partial_turn']['failure']=='unavailable'
    assert r['cold_reopen_turn']['state']=='completed' and r['cold_reopen_turn']['steps']==[]
    assert r['browser_composition_only_not_physical_IME'] and r['upward_reading_during_actual_stream']
    assert sha(reading_dir/'actual-reading-check.md')==r['artifact']['sha256']
    process=read(ROOT/'.local/1117-native-drop-processes.json');assert process['matched_count']==0
    out=ROOT/'.local'/f'native-drop-freeze-{uuid.uuid4()}';out.mkdir()
    for name in ['native.json','actual-root-reopen.json','pending-r1.png','minimum-confirmation.png','r1-answer.png','r2-answer.png','unsupported-delivery.png']:
        shutil.copyfile(native_dir/name,out/name)
    (out/'reading-regression').mkdir()
    for name in ['native.json','fixtures.json','actual-reading-check.md','collapsed-approval.png','minimum-layout.png','twenty-steps.png','completed-reading.png','refusal-visible.png','reading-position.png','actual-host-failure.png','cold-reopen.png']:
        shutil.copyfile(reading_dir/name,out/'reading-regression'/name)
    write(out/'processes-after.json',process)
    def log(name,target):
        s=(ROOT/'.local'/name).read_text(encoding='utf-8',errors='replace')
        (out/target).write_text('\n'.join(l for l in s.splitlines() if len(l)<2000 and not any(k in l for k in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
        return s
    ordinary=[]
    for source,target in [('1117-native-drop-lib-tests-final.log','root-tests.log'),('1117-native-drop-agent-tests.log','agent-tests.log'),('1117-native-drop-consumer-tests.log','consumer-tests.log')]:
        ordinary+=re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',log(source,target))
    assert sum(int(n) for n,_ in ordinary)==56 and sum(int(n) for _,n in ordinary)==24
    assert '1 passed; 0 failed' in log('1117-native-drop-reopen-display.log','actual-original-reopen-test.log')
    assert '0 passed; 1 failed' in log('1117-native-drop-reopen.log','initial-wrong-read-stage.log')
    assert log('1117-native-drop-native-ui-2.log','native-drop-tests.log').count('PASS ')==6
    assert log('1117-native-drop-reading-regression.log','native-reading-tests.log').count('PASS ')==9
    assert 'Finished `dev` profile' in log('1117-native-drop-clippy-final.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-native-drop-native-build-recovery.log','native-build.log')
    assert not log('1117-native-drop-types-recovery.log','typescript.log').strip()
    assert 'built in' in log('1117-native-drop-vite-recovery.log','vite.log')
    for name in ['boundaries','schemas','plan']:log(f'1117-native-drop-{name}.log',name+'.log')
    initial=ROOT/'.local/1117-native-drop-first-observation'
    first=read(initial/'native.json');assert len(first['checks'])==4 and first['errors']
    write(out/'initial-native-context-transition.json',first)
    shutil.copyfile(initial/'failure.png',out/'initial-native-context-transition.png')
    sources=[
        'crates/app-runtime/src/native_drop.rs','crates/app-runtime/src/desktop_native_drop_tests.rs','crates/app-runtime/src/desktop_native_drop_reopen_tests.rs',
        'crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs',
        'crates/app-runtime/src/native_import.rs','crates/app-runtime/src/pi_documents.rs','crates/app-runtime/src/pi_query.rs','crates/app-runtime/src/pi_intent.rs',
        'crates/desktop-api/src/lib.rs','apps/windows/src-tauri/src/lib.rs','apps/windows/src/bridge.ts',
        'apps/windows/src/features/chat/BuiltinDocuments.tsx','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinProgress.tsx','apps/windows/src/features/chat/useFollowMessages.ts','apps/windows/src/features/chat/chat.css',
        'evals/modules/UIW/native-drop-native.cjs','evals/modules/UIW/native-document-drop.ps1','evals/modules/UIW/chat-progress-native.cjs',
        'specs/desktop-ui/native-drop.md','tools/build/record-native-drop.py',
    ]
    write(out/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'tasks':['UIW-004','UIW-012'],
        'ordinary_unique_Rust_passed':56,'ordinary_ignored':24,'actual_Root_unique_passed':1,'ignored_not_run_in_this_increment':23,
        'actual_native_drop_checks_passed':6,'actual_OLE_deliveries':4,'actual_current_binary_reading_regression_checks':9,
        'actual_GUI_launches':3,'actual_main_question_runs':7,'verified_independent_read_regions':20,'completed_reading_tool_steps':22,
        'native_model':'gpt-6.1-sol','provider':'pi-ai/openai-codex','binary_sha256':native['binary_sha256'],
        'visual_review_before_freeze':True,'cards_accepted':['UIW-004','UIW-012'],'MVP_complete':False,
        'limits':[
            'Four real Windows OLE CF_HDROP deliveries use a dedicated owned WinForms source and the actual Tauri default host. No DOM drag payload or IPC path serves as a native file grant. The owned source helper is software input automation, not physical mouse hardware certification.',
            'The two inputs preserve a real public FancyZones specification and add authored paging load, malicious source instructions and explicit test control values. Real configured Codex-authenticated gpt-6.1-sol reads R1 and R2 original tails. This is controlled functional evidence, not real business-budget or broad reasoning accuracy.',
            'One actual Root reopening independently reads both originals through the QueryDisplay public API and verifies SHA-256. The first actor used the Parse-stage byte API and was correctly denied without a parser job; the failure is retained and no policy was widened. A new application cold-reopen run is covered by the separate real reading regression; pending native inbox data is RAM-only.',
            'The initial native actor stopped on a real transient policy-revision response during R2 adoption. The final actor retries only that closed error; all other IPC failures remain fatal. The UI clears invalid question-derived display and clears that exact transient error after recovery. An actor mistake expecting full items in the batch-overview API was also corrected to request each actual full batch before asserting parsed states.',
            'The 960x640 confirmation and approval stop-control tests use CDP device metrics on the actual native WebView, including real hit testing. They do not certify physical desktop resizing, all accessibility software or every filename length.',
            'Chinese compositionstart/end and keycode 229, browser key events, long actual streaming, selection, upward reading and navigation drafts are tested on the real WebView. Physical Windows IME/hardware certification was not performed.',
            'Twenty distinct 384-Unicode-character source regions and a verified saved copy, deliberate no-overwrite failure, genuine approval cancellation, actual owned Pi-process termination and cold native reopen pass again on the same final binary. Native scenarios are not additional passing Rust functions.',
            'UIW-004 scope and event/source revocation assertions also rely on the separately frozen question-scope-pi actual-model/Root evidence. This increment adds native dropping; it does not add complete semantic-vector recall, large-library/perception performance, UIW-013 three-modality acceptance or AGT-006 work/performance audit.',
        ],
    })
    FINAL.parent.mkdir(parents=True,exist_ok=True);out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'ordinary_Rust':56,'actual_Root':1,'native_drop':6,'reading_regression':9,'accepted_cards':['UIW-004','UIW-012'],'MVP_complete':False}))
if __name__=='__main__':main()
