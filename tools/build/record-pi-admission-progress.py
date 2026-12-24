"""Freeze actual diagnostic and scoped-stream fixes without accepting AGT-006."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
FINAL=ROOT/'evals/modules/AGT/evidence-progress/admission-streaming'
def read(path):return json.loads(path.read_text(encoding='utf-8-sig'))
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def write(path,data):path.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
def main():
    assert not FINAL.exists(),'Never overwrite frozen evidence'
    out=ROOT/'artifacts/agent/work-validation'
    after=read(out/'actual-multi-turn-regression.json')
    assert len(after['rows'])==4 and all(r['valid_completed_source_answer'] for r in after['rows'])
    assert all(r['same_process_reused_with_kernel_handles_held'] for r in after['rows'][1:])
    before=read(ROOT/'.local/1117-pi-before-shared-admission/actual-multi-turn-diagnostics.json')
    assert before['rows'][1]['turn']['failure_detail']=={'code':'model_admission_timeout','http_status':None}
    cancel=read(out/'actual-three-stage-cancel.json')
    assert len(cancel['cases'])==3 and all(c['owned_process_objects_exited'] and c['committed_or_pending_files']==0 for c in cancel['cases'])
    target=Path((ROOT/'.local/1117-question-scope-target.txt').read_text(encoding='utf-8-sig').strip())
    guard=read(target/'read-only-guard.json')
    assert guard['actual_configured_model']=='gpt-6.1-sol'
    assert guard['full_access_still_denied_markdown_and_docx'] and guard['actual_memory_consent_revocation_cleared_old_answer_and_scope']
    assert guard['old_broker_denied_after_revocation'] and guard['exports_created']==0
    stage=ROOT/'.local'/('admission-streaming-freeze-'+str(uuid.uuid4()));stage.mkdir()
    write(stage/'actual-before-diagnostic.json',before)
    write(stage/'actual-four-turn-regression.json',after)
    write(stage/'actual-three-stage-cancel.json',cancel)
    write(stage/'actual-readonly-and-revocation.json',guard)
    for folder in ['1117-pi-shared-deadline-before-dedup','1117-pi-before-text-coalescing','1117-pi-before-idle-polling','1117-pi-before-preflight-polling']:
        shutil.copyfile(ROOT/'.local'/folder/'actual-multi-turn-regression.json',stage/(folder+'.json'))
    def log(name):
        raw=(ROOT/'.local'/name).read_bytes()
        data=raw.decode('utf16' if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else 'utf-8-sig',errors='replace')
        (stage/name).write_text('\n'.join(line for line in data.splitlines() if len(line)<2000 and not any(s in line for s in ['LNK4099','libopenssl_sys','linker stdout:']))+'\n',encoding='utf8')
        return data
    totals=[]
    for name in ['1117-pi-final-root-tests.log','1117-pi-final-agent-tests.log','1117-pi-final-consumers.log']:
        totals+=re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored',log(name))
    assert sum(int(n) for n,_ in totals)==65 and sum(int(n) for _,n in totals)==32
    node=log('1117-pi-text-coalesced-node.log');assert '# pass 28' in node and '# fail 0' in node
    for name in ['1117-pi-all-polls-actual.log','1117-pi-final-cancel.log','1117-pi-final-readonly-revocation.log']:
        assert '1 passed; 0 failed' in log(name)
    assert 'Finished `dev` profile' in log('1117-pi-final-clippy-2.log')
    assert 'Finished `dev` profile' in log('1117-pi-final-native-build-2.log')
    assert not log('1117-pi-final-types.log').strip()
    assert 'built in' in log('1117-pi-final-vite.log')
    for name in ['1117-pi-diagnostic-node.log','1117-pi-actual-multiturn-diagnostics.log','1117-pi-actual-multiturn-diagnostics-2.log',
                 '1117-pi-shared-admission-actual.log','1117-pi-dedup-gate-actual.log','1117-pi-text-coalesced-actual.log','1117-pi-idle-poll-actual.log','1117-pi-final-clippy.log']:
        log(name)
    sources=['workers/agent/host.mjs','workers/agent/model-routing.mjs','workers/agent/failure-diagnostics.mjs','workers/agent/text-buffer.mjs',
             'workers/agent/test/failure-diagnostics.test.mjs','workers/agent/test/text-buffer.test.mjs','workers/agent/test/model-admission.test.mjs',
             'crates/agent-host/src/pi_process.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_intent.rs','crates/app-runtime/src/pi_processing.rs',
             'crates/app-runtime/src/desktop_work_cancel_tests.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinProgress.tsx',
             'specs/models/pi-runtime.json','specs/agent/stdio-v1.md','tools/build/freeze-pi-runtime.py','tools/build/record-pi-admission-progress.py',
             'evals/modules/AGT/work-validation-native.cjs','evals/modules/AGT/summarize-work-performance.py']
    write(stage/'source-sha256.json',{p:sha(ROOT/p) for p in sources})
    write(stage/'metrics.json',{'recorded_at':datetime.now().astimezone().isoformat(),'task':'AGT-006','card_status':'in_progress','accepted_cards':[],
        'ordinary_unique_Rust_passed':65,'ordinary_Node_passed':28,'ordinary_ignored_Rust':32,'current_explicit_actual_Root_functions_passed':3,
        'ignored_not_run_as_current_regressions':29,'actual_same_process_source_turns':4,'actual_cancel_phases':3,
        'model':'gpt-6.1-sol','provider':'pi-ai/openai-codex','binary_sha256':sha(ROOT/'target/debug/memoweave-desktop.exe'),
        'prior_full_observation':'../work-observations/metrics.json','new_full_work_and_ten_task_run_not_accepted':True,
        'limits':['This freezes verified incremental corrections, not AGT-006 or full MVP acceptance.',
            'The diagnostic two-turn observation captured a native admission timeout with no HTTP response; it is not a current functional-success assertion.',
            'Earlier three-of-four outcomes with native deadline failures are retained; gate deduplication, text coalescing and idle-poll changes are individually recorded rather than replacing failures.',
            'Four source turns and controlled cancellation/permission tests do not replace fresh three-workgroup and ten-task performance validation on the new binary.',
            'Native gate timings include debug builds, polling and local validation; these four controlled source tasks are not an inference percentile or an SLA.'], 'MVP_complete':False})
    FINAL.parent.mkdir(parents=True,exist_ok=True);stage.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'accepted_cards':[],'MVP_complete':False}))
if __name__=='__main__':main()
