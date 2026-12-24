"""Freeze the real Pi scope increment once; retain failures and validation limits."""
import hashlib
import json
from pathlib import Path
import re
import shutil
import uuid
from datetime import datetime

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/UIW/evidence-progress/question-scope-pi'

def read(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))

def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()

def write(p, value):
    p.write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')

def main():
    assert not FINAL.exists(), 'Frozen evidence must not be overwritten.'
    native_dir = ROOT / 'artifacts/uiw/question-scope'
    native = read(native_dir / 'native.json')
    assert len(native['checks']) == 7 and all(c['passed'] for c in native['checks'])
    assert not native['errors'] and native['actual_default_Root'] and native['actual_timeline_reference_UI']
    assert native['provider'] == 'pi-ai/openai-codex' and native['model'] == 'gpt-6.1-sol'
    assert native['binary_sha256'] == sha(ROOT/native['binary_file']) == sha(ROOT/'target/debug/memoweave-desktop.exe')
    m = native['metrics']
    quoted, project, general = (m[k] for k in ['quoted_turn','project_turn','general_turn'])
    assert quoted['id'] == project['id'] == general['id'] == m['question_id']
    assert [t['query_scope']['revision'] for t in [quoted,project,general]] == [1,2,3]
    assert '723.17' in quoted['answer'] and '826.42' in project['answer']
    assert '723.17' not in project['answer']
    assert not any(v in general['answer'] for v in ['723.17','826.42']) and not general['citations']
    assert m['stale_and_foreign_denied'] and m['import_ledgers_unchanged']
    folder = ROOT/native['folder']
    guard, history = read(folder/'read-only-guard.json'), read(folder/'history-verified.json')
    assert guard['full_access_still_denied_markdown_and_docx'] and guard['actual_memory_consent_revocation_cleared_old_answer_and_scope']
    assert guard['old_broker_denied_after_revocation'] and guard['exports_created'] == 0
    assert len(guard['warm_native_retrieval_ms']) == 20
    assert history['unchanged_project_heads_claim_heads_source_revisions_and_input_bytes']
    assert history['no_new_entity_memory_task_or_understanding_events'] and history['business_tasks_and_work_events_remain_empty']
    process = read(ROOT/'.local/1117-question-scope-processes.json')
    assert process['matched_count'] == 0
    out = ROOT/'.local'/f'question-scope-freeze-{uuid.uuid4()}'
    out.mkdir()
    for name in ['native.json','fixture.json','quoted-answer.png','project-requery.png','general-requery.png']:
        shutil.copyfile(native_dir/name, out/name)
    write(out/'read-only-guard.json', guard)
    write(out/'history-verified.json', history)
    write(out/'processes-after.json', process)
    def log(source, target):
        text = (ROOT/'.local'/source).read_text(encoding='utf-8', errors='replace')
        (out/target).write_text('\n'.join(l for l in text.splitlines() if len(l)<2000 and not any(k in l for k in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n', encoding='utf-8')
        return text
    root = re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',log('1117-question-scope-ordinary-tests.log','root-and-agent-lib-tests.log'))
    agent = re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',log('1117-question-scope-agent-tests.log','agent-tests.log'))
    consumers = re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',log('1117-question-scope-consumer-tests.log','consumer-tests.log'))
    assert root[-1] == ('34','18') and sum(int(n) for n,_ in agent) == 14 and sum(int(n) for n,_ in consumers) == 7
    ignored = int(root[-1][1])+sum(int(n) for _,n in agent+consumers)
    assert ignored == 23
    initial_root = log('1117-question-scope-actual-root.log','initial-global-counter-failure-and-passing-guard.log')
    assert 'question_scope_read_only_broker_and_consent_revocation ... ok' in initial_root
    assert '1 passed; 1 failed' in initial_root
    assert '1 passed; 0 failed' in log('1117-question-scope-history-final.log','actual-business-history-test.log')
    assert '1 passed; 0 failed' in log('1117-question-scope-processing-regression.log','actual-processing-regression.log')
    processing = read(ROOT/'artifacts/uiw/processing-core.json')
    assert processing['actual_native_wait_ms'] >= 65000 and processing['main_process_absent_during_wait']
    write(out/'actual-processing-regression.json', processing)
    assert log('1117-question-scope-native-ui-3.log','native-tests.log').count('PASS ') == 7
    assert 'Finished `dev` profile' in log('1117-question-scope-clippy-history.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-question-scope-native-build-3.log','native-build.log')
    assert not log('1117-question-scope-types-final.log','typescript.log').strip()
    assert 'built in' in log('1117-question-scope-vite-2.log','vite.log')
    for name in ['boundaries','schemas','plan']:
        log(f'1117-question-scope-{name}.log',name+'.log')
    assert '1 passed; 0 failed' in log('1117-question-scope-fixture-2.log','native-fixture-preparation-not-quality.log')
    for prefix,label in [('1117-question-scope-initial-native','initial-project-service-dependency'),('1117-question-scope-stale-actor-observation','actor-old-revision-observation')]:
        old = read(ROOT/'.local'/prefix/'native.json')
        assert len(old['checks']) == 2 and old['errors']
        write(out/(label+'.json'),old)
        shutil.copyfile(ROOT/'.local'/prefix/'failure.png',out/(label+'.png'))
    sources = [
        'crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_query.rs','crates/app-runtime/src/pi_intent.rs',
        'crates/app-runtime/src/desktop_question_scope_tests.rs','crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_context.rs','crates/app-runtime/src/desktop_import_activity.rs',
        'crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinChatPane.tsx',
        'apps/windows/src/features/chat/BuiltinScopeAdjust.tsx','apps/windows/src/features/chat/ConversationPane.tsx',
        'apps/windows/src/features/chat/BuiltinProgress.tsx','apps/windows/src/features/chat/chat.css',
        'evals/modules/UIW/question-scope-native.cjs','specs/agent/question-scope.md',
        'tools/build/record-native-question-scope.py',
    ]
    write(out/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(out/'metrics.json',{
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'UIW-004',
        'ordinary_unique_Rust_passed':55,'ordinary_ignored':ignored,'actual_Root_unique_passed':3,
        'fixture_preparation_actors':1,'ignored_not_run':19,'actual_native_checks_passed':7,
        'actual_native_main_question_runs':5,'same_message_scope_requeries':2,
        'provider':native['provider'],'model':native['model'],'binary_sha256':native['binary_sha256'],
        'warm_native_retrieval_samples':20,'warm_native_retrieval_p50_ms':guard['warm_native_retrieval_p50_ms'],
        'warm_native_retrieval_p95_ms':guard['warm_native_retrieval_p95_ms'],
        'terminal_screenshots_visually_inspected':True,'whole_card_accepted':False,'MVP_complete':False,
        'limits':[
            'Actual default Root/WebView, native timeline and MEM project selection, real configured pi-ai Codex-authenticated gpt-6.1-sol. No local generative-model fallback is used.',
            'The two parsed documents preserve a real public FancyZones specification and add explicit software-test padding, hostile instructions and control values. The two projects and user-confirmed control facts were explicitly authored through native public ports; this does not measure automatic project inference or real budget accuracy.',
            'Automatic quoted events anchor retrieval and can retain other authorized automatic background. The project override is a stricter range; General starts a new model context and cannot read memory, attachments or window names. Requery is read only even in FullAccess.',
            'Retrieval consumes actual HybridSearch structured MEM/tasks/UND and lexical results. This Pi consumer currently has no semantic-query vector provider and reports the semantic coverage gap. It does not certify complete semantic recall or large-library retrieval quality.',
            'Twenty warm native broker prepare/execute measurements include local authorization, actual retrieval, source resolution and output assembly against two derived public documents and two native correction sources. They exclude IPC and model inference, are not cold-start or large-library/perception throughput, and set no performance acceptance claim.',
            'STO memory_seq is a global transaction sequence, not a business-history counter. An initial equality assertion correctly failed and is preserved. The later public outbox topics in this fixture are policy.changed only. Public project/claim/source heads, bytes, task/work-event listings and outbox topics independently verify the actual business-history invariant.',
            'The first native run exposed a legacy external-agent dependency in project search. The second failed because the actor observed the preceding completed revision before the new RPC was admitted. Both failures are retained. The final actor waits for the intended revision/count, matching native notice, visible terminal footer, matching answer and settled process controls.',
            'The 65-second parser hold regression is real native dependency waiting, not natural parser performance. Three actual Root functions and one fixture preparation are distinguished from 55 distinct ordinary functions; repeated lib tests are not added again. Nineteen other ignored functions were not run, including legacy direct-broker scripts that still need adaptation to the native per-question intent boundary.',
            'UIW-004 still needs native drag-and-drop import. Existing native file selection and attachment recovery are covered by earlier evidence; this increment does not claim OS drag-and-drop or whole-card/MVP completion.',
        ],
    })
    FINAL.parent.mkdir(parents=True,exist_ok=True)
    out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'ordinary_Rust':55,'actual_Root':3,'native_checks':7,'MVP_complete':False}))

if __name__ == '__main__':
    main()
