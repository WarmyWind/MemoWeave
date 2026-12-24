"""Freeze UIW-013 related-processing choices; never overwrite accepted evidence."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/UIW/evidence-progress/related-processing'
def read(p): return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):
    with p.open('rb') as f: return hashlib.file_digest(f,'sha256').hexdigest()
def write(p,v): p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')

def main():
    assert not FINAL.exists(),'Frozen evidence is immutable; use a new increment.'
    native_dir=ROOT/'artifacts/uiw/related-processing'
    native=read(native_dir/'native.json'); core=read(ROOT/'artifacts/uiw/processing-core.json')
    assert len(native['checks'])==6 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert native['no_native_hold'] and native['model']=='gpt-6.1-sol' and native['provider']=='pi-ai/openai-codex'
    assert native['binary_sha256']==sha(ROOT/native['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
    m=native['metrics']; assert m['final_counts']=={'parsed':601} and m['target_ordinal']==600
    assert m['continue_background_still_active'] and m['cancel_background_still_active'] and m['final_UI_answer_and_notification_completed']
    assert m['session_refresh_ms']['samples']==30
    for case,amount in [(m['wait_turn'],'627.34'),(core['wait_turn'],'849.36')]:
        assert case['state']=='completed' and amount in case['answer'] and any(amount in c['text'] for c in case['citations'])
    for case in [m['continue_turn'],core['continue_turn']]:
        assert case['state']=='completed' and not case['citations'] and not re.search(r'\d+\.\d{2}',case['answer'])
    assert core['actual_native_wait_ms']>=65000 and core['main_process_absent_during_wait']
    assert core['ordinary_chat_without_processing_metadata_disclosure'] and core['deleting_source_clears_old_metadata_and_answer']
    assert core['background_import_not_cancelled_by_question_cancel'] and core['forged_and_foreign_tickets_denied']
    process=read(ROOT/'.local/1117-processing-processes.json');assert process['matched_count']==0
    out=ROOT/'.local'/f'related-processing-freeze-{uuid.uuid4()}';out.mkdir()
    for name in ['native.json','fixtures.json','pending-choices.png','waiting.png','final-answer.png']:
        shutil.copyfile(native_dir/name,out/name)
    write(out/'actual-root.json',core);write(out/'processes-after.json',process)
    def log(source,target):
        s=(ROOT/'.local'/source).read_text(encoding='utf-8',errors='replace')
        (out/target).write_text('\n'.join(line for line in s.splitlines() if len(line)<2000 and not any(k in line for k in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf-8')
        return s
    ordinary=log('1117-processing-regressions-final.log','ordinary-regressions.log')
    results=re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',ordinary)
    assert sum(int(n) for n,_ in results)==134 and sum(int(n) for _,n in results)==63
    assert '1 passed; 0 failed' in log('1117-processing-core-final.log','actual-root-tests.log')
    assert log('1117-processing-native-ui-final.log','native-tests.log').count('PASS ')==6
    assert 'Finished `dev` profile' in log('1117-processing-clippy-2.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-processing-native-build-final.log','native-build.log')
    assert not log('1117-processing-types-final.log','typescript.log').strip()
    assert 'built in' in log('1117-processing-vite.log','vite.log')
    for src,dst in [('1117-processing-boundaries.log','boundaries.log'),('1117-processing-generated-schemas.log','schemas.log'),('1117-processing-plan.log','plan.log')]:log(src,dst)
    log('1117-processing-core.log','initial-root-failure.log')
    log('1117-processing-clippy.log','initial-clippy-size.log')
    for prefix,label in [('1117-processing-initial-native','initial-checkbox'),('1117-processing-second-native','initial-adoption-timeout'),('1117-processing-third-native','initial-801-wait-timeout')]:
        previous=read(ROOT/'.local'/prefix/'native.json'); assert previous['errors']
        write(out/(label+'.json'),previous)
        shutil.copyfile(ROOT/'.local'/prefix/'failure.png',out/(label+'.png'))
    sources=[
        'crates/app-runtime/src/processing_imports.rs','crates/app-runtime/src/pi_processing.rs',
        'crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_import_memory.rs',
        'crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs',
        'crates/app-runtime/src/lib.rs','crates/desktop-api/src/lib.rs',
        'crates/app-runtime/src/desktop_processing_tests.rs',
        'apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinProcessing.tsx','apps/windows/src/features/chat/BuiltinProcessing.css',
        'evals/modules/UIW/related-processing-native.cjs','specs/agent/related-processing.md',
        'tools/build/record-related-processing.py',
    ]
    write(out/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'UIW-013','whole_card_accepted':False,'MVP_complete':False,
        'ordinary_unique_Rust_passed':134,'ordinary_ignored':63,'actual_Root_passed':1,'ignored_not_run':62,
        'actual_native_checks_passed':6,'provider':native['provider'],'model':native['model'],'binary_sha256':native['binary_sha256'],
        'controlled_wait_ms':core['actual_native_wait_ms'],'main_process_absent_during_controlled_wait':True,
        'natural_batch_files':601,'session_refresh_ms':m['session_refresh_ms'],
        'cancel_to_idle_ms':m['cancel_to_idle_ms'],'natural_wait_to_answer_ms':m['wait_to_answer_ms'],
        'admission_to_final_report_ms':round(datetime.fromisoformat(native['recorded_at'].replace('Z','+00:00')).timestamp()*1000-m['batch_started_at']),
        'limits':[
            'The 65-second Root wait deliberately holds a real AppContainer parser. It tests waiting beyond a tool budget, not natural latency. Its 33-file batch exercises authorized candidate truncation, independent ordinary chat and no unconditional filename disclosure.',
            'The native 601-file batch uses 600 explicitly authored unique tiny load files plus one public-specification derivative with a known authored tail control. Simulated historical mtimes are metadata, not claims about actual business time.',
            'The two tail amounts are software-test controls, not actual budgets. These cases verify complete-source reading and refusal to invent unavailable amounts, not general business-answer quality.',
            'The 30 session refreshes include IPC and native queue/scope reads with one selected related item under a small-data batch. They are not inference p95, semantic retrieval p95, full memory throughput or an exclusive-system benchmark. Other build/test work ran concurrently.',
            'Admission-to-final report is derived from the recorded post-original-admission timestamp and final report timestamp; it excludes earlier original saving and includes polling, model requests, UI and other system load. The raw submission-to-observation field is null because its start timestamp was not assigned; no submission latency is claimed. Cancellation measures observation of request idle, not joining every OS subprocess.',
            'The first native checkbox attempt checked React state before asynchronous native persistence completed. The next attempt assumed a batch detail within 30 seconds while native originals were still being saved. The 801-file attempt reached a 240-second harness wait limit while import was still progressing. Those failed attempts are preserved; the final unheld run has an explicitly larger observation limit.',
            'The initial Root attempt observed a choice before the native waiter consumed it; the UI phase is now changed at decision acceptance. The strict enum-size failure was resolved with a boxed optional processing DTO without changing IPC JSON.',
            'The default 63 ignored Rust tests include the one explicitly run actual Root test; 62 were not run in this increment. Native checks are scenarios, not additional Rust test functions; earlier repeated runs are not added to the passing count.',
            'The current natural workflow proves import-reading dependency waits. MEM queue states are consumed through its public interface; no new natural memory-organization throughput or waiting-model benchmark is claimed. Optional work-understanding jobs are not silently promoted to mandatory memory dependencies.',
            'Three actual attachment formats from the earlier increment are not three input modalities. UIW-012 and the remaining multi-modal association and session recovery work still constrain whole-card acceptance.',
        ],
    })
    FINAL.parent.mkdir(parents=True,exist_ok=True);out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'ordinary_Rust':134,'actual_Root':1,'native_checks':6,'MVP_complete':False}))

if __name__=='__main__':main()
