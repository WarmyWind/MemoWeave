"""Freeze the real session-import crash/cancellation increment for UIW-013."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/UIW/evidence-progress/session-import-recovery'

def read(p): return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):
    with p.open('rb') as f: return hashlib.file_digest(f,'sha256').hexdigest()
def write(p,v): p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')

def main():
    assert not FINAL.exists(),'Use a new increment; frozen evidence is immutable.'
    native_dir=ROOT/'artifacts/uiw/session-import-recovery'
    native=read(native_dir/'native.json');crashes=read(ROOT/'artifacts/ingestion/session-journal.json')
    assert len(native['checks'])==10 and all(c['passed'] for c in native['checks']) and native['errors']==[]
    assert native['model']=='gpt-6.1-sol' and native['provider']=='pi-ai/openai-codex' and native['actual_model_tasks']==1
    assert native['metrics']['actual_inflight_upload_cancelled'] and native['metrics']['malformed_temporary_pdf_failed_not_cancelled']
    assert native['metrics']['saved_event_visible_in_timeline_and_graph'] and native['metrics']['final_UI_answer_and_notification_completed']
    assert native['binary_sha256']==sha(ROOT/native['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
    assert crashes['actual_default_root'] and crashes['actual_child_exits']==3 and crashes['inference_requests']==0
    assert [v['recovered_state'] for v in crashes['cases']]==['missing_input','parsed','parsed']
    assert [v['source_rows'] for v in crashes['cases']]==[0,1,1]
    assert all(v['actual_exit']==93 and v['stable_second_reopen'] and v['graph_visible'] for v in crashes['cases'])
    assert len(crashes['cancelled_cases'])==2 and all(v['cancelled'] and v['no_resume_on_reopen'] for v in crashes['cancelled_cases'])
    assert [v['source_rows'] for v in crashes['cancelled_cases']]==[0,1] and crashes['malformed_pdf_failed_ledger']
    process=read(ROOT/'.local/1117-session-journal-processes.json');assert process['matched_count']==0
    out=ROOT/'.local'/f'session-import-recovery-freeze-{uuid.uuid4()}';out.mkdir()
    for name in ['native.json','fixtures.json','attached.png','actual-drafts.png','actual-md.md','actual-docx.docx']:
        shutil.copyfile(native_dir/name,out/name)
    write(out/'actual-crash-matrix.json',crashes);write(out/'processes-after.json',process)
    initial=read(ROOT/'.local/1117-session-journal-initial-native/native.json');assert len(initial['checks'])==2 and initial['errors']
    write(out/'initial-native-failure.json',initial)
    shutil.copyfile(ROOT/'.local/1117-session-journal-initial-native/failure.png',out/'initial-native-failure.png')
    second=read(ROOT/'.local/1117-session-journal-second-native/native.json');assert len(second['checks'])==9 and second['errors']==[]
    write(out/'intermediate-native-nine-checks.json',second)
    def log(name,target):
        text=(ROOT/'.local'/name).read_text(encoding='utf-8',errors='replace')
        (out/target).write_text('\n'.join(s for s in text.splitlines() if len(s)<2000 and not any(k in s for k in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
        return text
    ordinary=log('1117-session-journal-regressions-final.log','ordinary-regressions.log')
    assert sum(int(v) for v in re.findall(r'test result: ok\. (\d+) passed',ordinary))==47
    assert sum(int(v) for v in re.findall(r'test result: ok\. \d+ passed; 0 failed; (\d+) ignored',ordinary))==26
    assert '1 passed; 0 failed' in log('1117-session-journal-matrix-verified.log','actual-crash-tests.log')
    core=log('1117-session-journal-document-core.log','document-core-regression.log');assert '1 passed; 0 failed' in core
    measured=json.loads(re.search(r'SESSION_DOCUMENT_METRICS (\{[^\n]+\})',core)[1]);assert measured['read_samples']==30 and measured['run_only_content_tables_unchanged']
    assert log('1117-session-journal-native-ui-final.log','native-tests.log').count('PASS ')==10
    assert 'Finished `dev` profile' in log('1117-session-journal-clippy-verified.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-session-journal-native-build-complete.log','native-build.log')
    assert 'FAILED' in log('1117-session-journal-native-core.log','initial-parse-only-read-api.log')
    log('1117-session-journal-clippy.log','initial-clippy.log');log('1117-session-journal-clippy-2.log','initial-test-hook-clippy.log')
    log('1117-session-journal-native-ui-initial.log','initial-native-tests.log')
    for artifact in native['metrics']['artifacts']:
        name='actual-md.md' if artifact['name'].endswith('.md') else 'actual-docx.docx'
        assert sha(out/name)==artifact['sha256']
    sources=[
        'crates/app-runtime/src/session_import_activity.rs','crates/app-runtime/src/desktop_imports.rs',
        'crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_documents.rs','crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_session_journal_tests.rs','crates/app-runtime/src/desktop_document_tests.rs',
        'evals/modules/UIW/session-import-recovery-native.cjs','evals/modules/AGT/prepare-session-documents.py',
        'apps/windows/src/features/chat/BuiltinDocuments.tsx','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'specs/agent/session-documents.md','tools/build/record-session-import-recovery.py',
    ]
    write(out/'source-sha256.json',{name:sha(ROOT/name) for name in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'UIW-013','related_provider_task':'ING-007',
        'actual_default_root':True,'actual_native_checks_passed':10,'ordinary_unique_Rust_passed':47,'actual_Root_passed':2,
        'three_child_exits_are_actors_not_extra_passing_Rust_tests':True,'ordinary_ignored':26,'ignored_not_run':23,
        'actual_crash_cuts':3,'actual_cancel_cuts':2,'actual_malformed_pdf_R1_R2_contrast':True,
        'model':'gpt-6.1-sol','provider':'pi-ai/openai-codex','binary_sha256':native['binary_sha256'],
        'single_upload_cancel_to_terminal_notice_ms':native['metrics']['cancel_to_terminal_notice_ms'],
        'single_model_attachment_task_ms':native['metrics']['task_ms'],'document_reader_regression':measured,
        'whole_card_accepted':False,'MVP_complete':False,
        'limits':[
            'The three real child actors exit with code 93 at trusted native journal/raw/parsed cuts. They are not production env or IPC fault switches, and are not counted as three extra passing Rust test functions.',
            'The default twenty-six ignored tests include the two explicitly run Root tests and one child actor used three times; twenty-three were not run. Completed ledger rows do not reparse on the next open; interrupted unpublished rows may legitimately advance representation revision.',
            'An unaccepted source becomes missing_input. Already accepted original bytes are retained across cancellation and can be inspected or deleted; cancellation is not rollback.',
            'The first UI attempt waited for running while the producer had only emitted queued; its synthetic text also exceeded the fixed 4MiB extracted-text budget. Those observations are preserved, not interpreted as a successful cancellation or large-document benchmark.',
            'The valid cancellation fixture uses 10000 authored lines within the declared representation limit. The intermediate nine-check UI run and final ten-check run each use one actual configured model task; repeated scenarios are not added as independent passing checks.',
            'Cancellation timing includes IPC/polling and notification observation, not proof that every OS child joined within that interval. Post-run process observations are limited to the owned workflow paths.',
            'The public specification derivatives contain explicit software-test amounts and an embedded untrusted instruction. Correct drafts and exact quotes do not prove general business quality or full corpus coverage.',
            'The source-reader p95 is thirty reads of one small parsed first page; model task latency is a single network/tool task, not inference p95 or an exclusive-system benchmark.',
            'Strongly related background-job wait/continue/cancel question paths remain required for UIW-013; this increment completes upload interruption/recovery, not that whole card or the full MVP.',
        ],
    })
    out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'native':10,'ordinary_Rust':47,'actual_Root':2,'whole_card_accepted':False}))

if __name__=='__main__':main()
