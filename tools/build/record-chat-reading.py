"""Freeze native UIW-012 tool trace, reading, failure and reopen evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/UIW/evidence-progress/chat-reading-settled'
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def write(p,v):p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')

def main():
    assert not FINAL.exists(),'Do not overwrite frozen evidence.'
    native_dir=ROOT/'artifacts/uiw/chat-progress';native=read(native_dir/'native.json');m=native['metrics']
    assert len(native['checks'])==9 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['actual_configured_model']=='gpt-6.1-sol' and native['provider']=='pi-ai/openai-codex' and native['actual_launches']==2
    assert native['binary_sha256']==sha(ROOT/native['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
    assert m['stop_in_viewport_during_approval'] and m['minimum_layout_960_640_stop_visible'] and m['minimum_stop_actual_click_hits'] and m['final_UI_answer_and_notification_completed'] and m['final_UI_no_stop_or_thinking']
    assert m['browser_composition_only_not_physical_IME'] and m['upward_reading_during_actual_stream']
    pending=m['pending_turn'];done=m['completed_turn'];steps=done['steps']
    assert len(steps)>=22 and len(steps)==done['tool_calls']==len({s['id'] for s in steps})
    assert sum(s['tool']=='read_session_document' and s['state']=='completed' for s in steps)==20
    assert all(s['state']=='completed' for s in steps) and pending['steps'][-1]['state']=='waiting_approval'
    assert all(set(s)=={'id','tool','state','failure'} for s in steps)
    assert '638.29' in done['answer'] and any('638.29' in c['text'] for c in done['citations'])
    assert sha(native_dir/'actual-reading-check.md')==m['artifact']['sha256']
    draft=(native_dir/'actual-reading-check.md').read_text(encoding='utf-8')
    assert all(f'BLOCK-CONTROL-{n:02}' in draft for n in range(20)) and '638.29' in draft
    assert any(s['tool']=='write_markdown' and s['state']=='failed' for s in m['refusal_turn']['steps'])
    assert m['cancelled_turn']['state']=='cancelled' and all(s['state'] not in ['running','waiting_approval'] for s in m['cancelled_turn']['steps'])
    assert m['failed_partial_turn']['state']=='failed' and m['failed_partial_turn']['failure']=='unavailable' and len(m['failed_partial_turn']['answer'])>1000
    assert m['actual_killed_owned_Pi_pid']>0 and m['cold_reopen_turn']['state']=='completed' and m['cold_reopen_turn']['steps']==[]
    process=read(ROOT/'.local/1117-chat-progress-processes.json');assert process['matched_count']==0
    out=ROOT/'.local'/f'chat-reading-freeze-{uuid.uuid4()}';out.mkdir()
    for name in ['native.json','fixtures.json','actual-reading-check.md','collapsed-approval.png','minimum-layout.png','twenty-steps.png','completed-reading.png','refusal-visible.png','reading-position.png','actual-host-failure.png','cold-reopen.png']:
        shutil.copyfile(native_dir/name,out/name)
    write(out/'processes-after.json',process)
    def log(source,target):
        s=(ROOT/'.local'/source).read_text(encoding='utf-8',errors='replace')
        (out/target).write_text('\n'.join(line for line in s.splitlines() if len(line)<2000 and not any(k in line for k in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
        return s
    ordinary=[]
    for name in ['agent-tests','root-tests','consumer-tests']:
        filename='root-tests-final' if name=='root-tests' else name
        s=log(f'1117-chat-progress-{filename}.log',name+'.log')
        ordinary.extend(re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',s))
    assert sum(int(n) for n,_ in ordinary)==55 and sum(int(n) for _,n in ordinary)==20
    assert '1 passed; 0 failed' in log('1117-chat-progress-processing-regression.log','actual-processing-regression.log')
    processing=read(ROOT/'artifacts/uiw/processing-core.json');assert processing['actual_native_wait_ms']>=65000 and processing['main_process_absent_during_wait']
    write(out/'actual-processing-regression.json',processing)
    assert log('1117-chat-progress-native-ui-settled-final.log','native-tests.log').count('PASS ')==9
    assert 'Finished `dev` profile' in log('1117-chat-progress-clippy-final.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-chat-progress-native-build-hit.log','native-build.log')
    assert not log('1117-chat-progress-types-minimum.log','typescript.log').strip()
    assert 'built in' in log('1117-chat-progress-vite-hit.log','vite.log')
    for name in ['boundaries','schemas','plan']:log(f'1117-chat-progress-{name}.log',name+'.log')
    for prefix,label in [('1117-chat-progress-initial-native','initial-clipped-layout'),('1117-chat-progress-layout-native','intermediate-notification-lag')]:
        old=read(ROOT/'.local'/prefix/'native.json');assert len(old['checks'])==9 and not old['errors']
        write(out/(label+'.json'),old)
    shutil.copyfile(ROOT/'.local/1117-chat-progress-initial-native/twenty-steps.png',out/'initial-clipped-layout.png')
    shutil.copyfile(ROOT/'.local/1117-chat-progress-layout-native/cold-reopen.png',out/'intermediate-notification-lag.png')
    mismatch=read(ROOT/'.local/1117-chat-progress-reader-description-failure/native.json');assert len(mismatch['checks'])==3 and mismatch['errors']
    write(out/'initial-reader-description-conflict.json',mismatch)
    shutil.copyfile(ROOT/'.local/1117-chat-progress-reader-description-failure/failure.png',out/'initial-reader-description-conflict.png')
    log('1117-chat-progress-native-ui-final.log','initial-reader-description-conflict.log')
    intermediate=read(ROOT/'.local/1117-chat-progress-reader-native-before-minimum/native.json');assert len(intermediate['checks'])==9 and not intermediate['errors']
    write(out/'intermediate-before-minimum-layout.json',intermediate)
    clipped=read(ROOT/'.local/1117-chat-progress-minimum-clipped/native.json');assert len(clipped['checks'])==9 and not clipped['errors']
    write(out/'intermediate-minimum-clipped.json',clipped)
    shutil.copyfile(ROOT/'.local/1117-chat-progress-minimum-clipped/minimum-layout.png',out/'intermediate-minimum-clipped.png')
    sources=[
        'crates/agent-host/src/pi_process.rs','crates/app-runtime/src/pi_progress.rs',
        'crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_documents.rs','crates/app-runtime/src/lib.rs','crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinProgress.tsx','apps/windows/src/features/chat/useFollowMessages.ts',
        'apps/windows/src/features/chat/chat.css','evals/modules/UIW/chat-progress-native.cjs',
        'evals/modules/UIW/prepare-reading-blocks.py','specs/desktop-ui/builtin-progress.md',
        'specs/agent/native-tool-progress.md','tools/build/record-chat-reading.py',
    ]
    write(out/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'UIW-012','related_provider_task':'AGT-006',
        'ordinary_unique_Rust_passed':55,'ordinary_ignored':20,'actual_Root_passed':1,'ignored_not_run':19,
        'actual_native_checks_passed':9,'actual_native_launches':2,'actual_native_requested_turns':5,
        'native_completed_turns':3,'native_deliberately_cancelled_turns':1,'native_deliberately_failed_turns':1,
        'model':native['actual_configured_model'],'provider':native['provider'],'binary_sha256':native['binary_sha256'],
        'verified_read_calls':20,'completed_work_trace_steps':len(steps),'single_read_to_approval_ms':m['read_to_approval_ms'],
        'actual_long_partial_answer_chars':len(m['failed_partial_turn']['answer']),
        'whole_card_accepted':False,'MVP_complete':False,'supersedes_UI_snapshot_in':'evals/modules/UIW/evidence-progress/chat-reading',
        'limits':[
            'The final nine native scenarios use actual configured Codex-authenticated gpt-6.1-sol and genuine local input parsing, broker calls, approval and NTFS writes. Twenty calls read twenty independent 384-Unicode-character regions containing all characters of one real public specification plus explicitly authored markers, padding and a test amount; this is not twenty real business documents or a general reasoning-quality score.',
            'Browser compositionstart/end, keycode 229 and Unicode text insertion validate WebView event handling. They are not physical keyboard, Windows IME or accessibility-software certification.',
            'The first nine-scenario run had enabled but offscreen stop controls during approval; screenshot review detected the gap. The second run fixed layout and added a viewport assertion, but its final screenshot preceded the notification refresh. A third attempt correctly failed after the model followed the reader description literally and combined the requested twenty smaller reads into two default-size reads. The existing 1..4096 bounds are unchanged; the description now distinguishes the 4096 default from an explicitly requested smaller page or region. Those observations and the successful intermediate run before minimum-layout checks are preserved, not added to the final passing count.',
            'The initial chat-reading freeze waited for native terminal state and the visible notification summary but its cold-reopen screenshot still had thinking/stop controls. That frozen record is retained as intermediate evidence and is superseded for UI settlement. The final run additionally waits for the same article to have a completed-process summary (or none for a no-tool turn) and no stop button; terminal screenshots are visually inspected before a separate freeze call. Waiting-approval screenshots intentionally show nonterminal state.',
            'The default layout and allowed 960x640 minimum are checked during a real approval wait; the minimum uses WebView CDP device metrics on the actual app, not a physical desktop window-resize certification. An intermediate minimum-layout screenshot exposed ancestor clipping despite an in-viewport rectangle; it is preserved. The final check additionally hit-tests the stop button center and opposite inside corners, above the actual status bar, and leaves a readable message area.',
            'The owned Pi process was actually terminated while real text streamed, producing a partial failed answer and a specific visible connection failure. It does not simulate an arbitrary remote-provider fault or prove every possible model error.',
            'Cold reopening uses the same profile and configured model. It proves a new session has no old temporary input or approval, preserves an explicitly saved copy, and can answer again. It does not claim persistent chat-history restoration or physical deletion of all temporary storage by the screenshot time.',
            'One read-to-approval duration includes model, tools and observation. It is neither cold-start inference nor p50/p95. The separate 65-second native parser hold is a dependency-wait regression, not natural memory or perception throughput.',
            'The 55 ordinary tests are distinct functions across the agent host, runtime library and four consumer suites. Of their twenty default ignored tests, one actual Root processing test was explicitly run; nineteen were not run. Native scenarios and repeated runs are not extra passing Rust functions.',
            'UIW-004 prerequisite work remains unaccepted. This delivers UIW-012 trace and interaction behavior while leaving the whole card and full MVP unaccepted; AGT-006 still requires its full three-group work and ten-task performance audit.',
        ],
    })
    FINAL.parent.mkdir(parents=True,exist_ok=True);out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'ordinary_Rust':55,'actual_Root':1,'native_checks':9,'MVP_complete':False}))

if __name__=='__main__':main()
