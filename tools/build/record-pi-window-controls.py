"""Freeze default Pi window-control integration without completing the MVP."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/AGT/evidence-progress/pi-window-controls'

def read(path):return json.loads(path.read_text(encoding='utf-8-sig'))
def sha(path):
    with path.open('rb') as stream:return hashlib.file_digest(stream,'sha256').hexdigest()
def write(path,value):path.write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')

def main():
    assert not FINAL.exists(),'Frozen evidence is immutable; use another increment.'
    raw=ROOT/'artifacts/agent/window-controls';native=read(raw/'native.json');core=read(raw/'core-native.json')
    assert len(native['checks'])==8 and all(c['passed'] for c in native['checks']) and native['errors']==[]
    assert native['actual_default_Root'] and native['actual_native_UIA'] and native['actual_pi_ai_codex_auth']
    assert native['model']=='gpt-6.1-sol' and not native['working_memory_enabled']
    assert 'last_window_options' not in native['metrics'],'Do not freeze unrelated window titles.'
    assert sha(ROOT/native['binary_file'])==native['binary_sha256']
    assert core['actual_default_Root'] and core['actual_native_UIA'] and core['actual_model_requests']==0
    assert core['actual_expiry_wait_ms']>=61000 and core['expired_prepare_denied']
    assert core['read_only_full_access_denied'] and core['forged_token_extra_hwnd_cross_session_and_used_token_denied']
    for mode,count in [('request_approval',3),('auto_approve',3),('full_access',0)]:
        result=native['metrics'][mode];assert result['approvals']==count and result['actual_owned_file_deleted']
        assert result['actual_submission']['body']=='PUBLIC_TEST_SUBMISSION' and result['turn']['tool_calls']>=6
    assert native['metrics']['browser_second_HTTP_received']
    docx_dir=ROOT/'artifacts/agent/original-source-native';docx=read(docx_dir/'native.json')
    assert len(docx['checks'])==4 and all(c['passed'] for c in docx['checks']) and docx['model']=='gpt-6.1-sol'
    assert docx['binary_sha256']==native['binary_sha256'],'Both current native workflows must use the same final binary.'
    processes=read(ROOT/'.local/1117-pi-controls-processes.json');assert processes['matched_count']==0
    out=ROOT/'.local'/f'pi-window-controls-freeze-{uuid.uuid4()}';out.mkdir()
    for name in ['native.json','core-native.json','actual-approval-request_approval.png','actual-approval-auto_approve.png','actual-finished-full_access.png','actual-unknown.png','actual-browser.png']:
        shutil.copyfile(raw/name,out/name)
    write(out/'processes-after.json',processes)
    write(out/'draft-regression.json',docx)
    for name in ['actual-draft.md','actual-draft.docx','actual-drafts.png']:shutil.copyfile(docx_dir/name,out/('regression-'+name))
    def log(name,target):
        data=(ROOT/'.local'/name).read_bytes();text=data.decode('utf-8',errors='replace')
        (out/target).write_text('\n'.join(line for line in text.splitlines() if len(line)<2000 and not any(s in line for s in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
        return text
    assert log('1117-pi-controls-final-native.log','native-tests.log').count('PASS ')==8
    assert '1 passed; 0 failed' in log('1117-pi-controls-core-native.log','core-native-tests.log')
    agent=log('1117-pi-controls-agent-tests.log','agent-tests.log');root=log('1117-pi-controls-root-regressions.log','root-tests.log')
    assert 'test result: FAILED' not in agent+root
    assert sum(int(x) for x in re.findall(r'test result: ok\. (\d+) passed',agent))==14
    assert '33 passed; 0 failed' in root
    assert 'Finished `dev` profile' in log('1117-pi-controls-clippy.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-pi-controls-release-build.log','native-build.log')
    assert 'built in' in log('1117-pi-controls-ui-build.log','frontend-build.log')
    log('1117-pi-controls-ui-types.log','frontend-types.log')
    assert log('1117-pi-controls-draft-regression.log','draft-native-tests.log').count('PASS ')==4
    log('1117-pi-controls-catalog-initial.log','initial-hidden-fixture.log')
    # This first failure predates window-option diagnostics and contains no
    # unrelated window titles; later catalogs only record owned fixture labels.
    write(out/'initial-hidden-fixture.json',read(ROOT/'.local/1117-pi-controls-catalog-initial.json'))
    log('1117-pi-controls-ui-config-initial.log','initial-build-command-path.log')
    sources=[
        'crates/agent-host/src/lib.rs','crates/agent-host/src/pi_permission_tests.rs','crates/agent-host/tests/broker.rs','crates/agent-host/tests/one_use_authorizer.rs',
        'crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_windows.rs','crates/app-runtime/src/pi_window_controls.rs',
        'crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_control_tests.rs','crates/app-runtime/src/imported_memory.rs','crates/app-runtime/src/pi_originals.rs',
        'crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinWindowPicker.tsx','apps/windows/src/features/chat/BuiltinToolApproval.tsx',
        'evals/modules/EXE/window-controls-fixture.ps1','evals/modules/AGT/window-controls-native.cjs','evals/modules/AGT/activate-owned-browser.py',
        'specs/agent/window-controls.md','tools/build/record-pi-window-controls.py',
    ]
    write(out/'source-sha256.json',{name:sha(ROOT/name) for name in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'AGT-004','actual_default_Pi':True,'provider':'pi-ai/openai-codex','model':'gpt-6.1-sol',
        'native_checks_passed':8,'native_Root_tool_check_passed':1,'ordinary_unique_Rust_checks_passed':47,'ordinary_unique_ignored':13,'ignored_not_run':12,
        'strict_clippy_all_targets':True,'current_binary_sha256':native['binary_sha256'],'control_helper_sha256':native['worker_sha256'],
        'mode_approval_counts':{'request_approval':3,'auto_approve':3,'full_access':0},
        'mode_single_task_ms':{mode:native['metrics'][mode]['elapsed_ms'] for mode in ['request_approval','auto_approve','full_access']},
        'actual_token_expiry_wait_ms':core['actual_expiry_wait_ms'],'native_action_side_effects_independently_verified':True,
        'actual_saved_draft_regression_ms':docx['metrics']['task_ms'],'related_working_memory_disabled_for_controls':True,
        'whole_card_accepted':False,'MVP_complete':False,
        'limits':[
            'Actual WinForms and isolated Chrome loopback fixtures, with authored public test payloads. No messages to third parties or arbitrary-application quality claim.',
            'Request/auto modes each obtain three actual UI approvals after independent no-effect checks. Full access still requires explicitly selected native window/control consent.',
            'Native Root/broker scope checks make zero model requests; they use the production question-scope builder and real UIA, with an explicit privileged test actor rather than production IPC for raw tools.',
            'Native token expiry uses a real 61-second wait; broker logical test ticks remain small to isolate the observation deadline.',
            'Action metadata and successful HRESULT are not independent business verification. Ambiguous helper result locks actions, and the actual configured model stopped without retrying.',
            'Chrome is an owned loopback profile; the model uses UIA only for browser control. Its page scripts implement the fixture business handler, not injected control or CDP.',
            'Only owned fixtures are brought topmost. Production foreground/visibility/instance gates remain closed; no guarantee for all transparent overlays or custom-drawn controls.',
            'Observed process cleanup matches owned fixture/helper signatures; it is not a claim that all system browser or COM services stopped.',
            'Single full task times include network/model latency, approvals and native calls; they are not inference p95 or sustained desktop SLA.',
            'New document parsing/selection, multiple-unit attachment matrix and all mid-call withdrawal stages remain outside this accepted increment; AGT-004 stays in progress.',
        ],
    })
    out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'native':8,'core_native':1,'ordinary_unique_Rust':47,'whole_card_accepted':False}))

if __name__=='__main__':main()
