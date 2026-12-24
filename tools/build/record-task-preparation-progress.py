"""Keep initial EXE-004 actual successes/failures separate from fast-path tests."""
from datetime import datetime, timezone, timedelta
from pathlib import Path
import hashlib
import json
import shutil

ROOT=Path(__file__).resolve().parents[2]
BASE=ROOT/'artifacts/execution/task-preparation'
DEST=ROOT/'evals/modules/EXE/evidence-progress/task-preparation-initial'
def read(p): return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p,v):p.write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
def log(name):
    raw=(ROOT/'.local'/name).read_bytes()
    value=raw.decode('utf-16') if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else raw.decode('utf-8',errors='replace')
    return '\n'.join(line for line in value.splitlines() if len(line)<1400 and not any(s in line for s in ['LNK4099','linker stdout:','libopenssl_sys-']))+'\n'
def main():
    assert not DEST.exists(),'retain immutable progress'
    success=read(BASE/'complete-3/metrics.json');assert success['passed'] and len(success['file_receipts'])==2
    assert success['task_stage']['state']=='awaiting_acceptance' and success['no_automatic_delivery_or_completion']
    for receipt in success['file_receipts']:assert sha(BASE/'complete-3'/receipt['name'])==receipt['sha256']
    assert not read(BASE/'complete/metrics.json')['passed'] and not read(BASE/'same-name-2/metrics.json')['passed']
    DEST.mkdir(parents=True)
    for name in ['complete','complete-2','same-name','same-name-2','complete-3']:shutil.copytree(BASE/name,DEST/name)
    before=read(BASE/'complete/input.json');folder=ROOT/before['profile_folder'];failed=read(BASE/'complete/last-native.json')
    for receipt in failed['artifacts']:
        original=folder/'profile/exports'/receipt['name'];assert sha(original)==receipt['sha256'];shutil.copy2(original,DEST/'complete'/receipt['name'])
    folder=ROOT/read(BASE/'complete-3/input.json')['profile_folder']
    cold=read(folder/'cold-inspection.json');assert not cold['business_completed'];shutil.copy2(folder/'cold-inspection.json',DEST/'complete-3/cold-inspection.json')
    folder=ROOT/read(BASE/'same-name-2/input.json')['profile_folder']
    for name in ['query-inspection.json','query-inspection-after.json']:shutil.copy2(folder/name,DEST/name)
    names=['1118-exe004-preparation-tests.log','1118-exe004-root-regression.log','1118-exe004-guard-regression.log','1118-exe004-guard-regression-2.log','1118-exe004-metadata-guard-tests.log','1118-exe004-fast-guard-regression.log','1118-exe004-fast-guard-strict.log','1118-exe004-complete-native.log','1118-exe004-complete-native-2.log','1118-exe004-complete-native-3.log','1118-exe004-complete-3-cold.log','1118-exe004-same-name-native.log','1118-exe004-same-name-native-2.log','1118-exe004-missing-date-fixture.log','1118-exe004-missing-date-fixture-2.log','1118-exe004-task-query-before.log','1118-exe004-task-query-after.log','1118-exe004-owned-tool-node.log','1118-exe004-all-agent-node.log','1118-exe004-all-agent-node-2.log','1118-exe004-native-build-3.log']
    for name in names:(DEST/name).write_text(log(name),encoding='utf-8')
    paths=['crates/app-runtime/src/pi_preparation.rs','crates/app-runtime/src/pi_copy_guard.rs','crates/app-runtime/src/desktop_preparation_tests.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/pi_files.rs','crates/app-runtime/src/pi_query.rs','crates/app-runtime/src/native_copy_publication.rs','crates/app-runtime/src/desktop_modules.rs','crates/agent-host/src/pi_process.rs','crates/retrieval/src/tokenizer.rs','crates/retrieval/src/hybrid.rs','workers/agent/host.mjs','workers/agent/test/model-admission.test.mjs','workers/agent/test/fixtures/legacy-tool-clock.mjs','specs/models/pi-runtime.json','specs/execution/task-preparation.md','resources/agent-skills/bundle.json','resources/agent-skills/bundle.sha256','evals/modules/EXE/task-preparation-native.cjs','tools/build/record-task-preparation-progress.py']
    write(DEST/'current-wip-source-sha256.json',{p:sha(ROOT/p) for p in paths})
    metrics={'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'task':'EXE-004','status':'in_progress','accepted':False,'MVP_complete':False,'actual_short_goal':'帮我准备出来','actual_model':'gpt-6.1-sol','actual_successful_native_cases':1,'actual_independently_verified_files':2,'actual_task_stage':'awaiting_acceptance','actual_short_goal_ms':success['short_goal_elapsed_ms'],'slow_registration_timings':[r['publication']['registration_timing'] for r in success['file_receipts']],'ordinary_unique_Rust':90,'default_ignored_Rust':44,'controlled_Node_protocol_tests':29,'limits':['Native baseline and failures have their own binary hashes; the source manifest describes current unaccepted fast-path WIP.','Native task inputs and extraction are explicitly authored controls; settings-search.md is a real public document.','Same-name native recall failed; actual Root query diagnosis changed [2,0,0] to [2,2,2], not yet a successful full native clarification case.','Missing-date preparation first failed due to a candidate assumption; Core review fixed the producer, full native date scenario remains pending.','Full input checks were measured at 185658/157087 ms registration; a fast guard is implemented and ordinarily tested but has no accepted performance result here.','A controlled test clock advances the legacy independent tool timer; this is not a physical 60-second wait.','No final EXE-004 acceptance or full MVP claim.']}
    write(DEST/'metrics.json',metrics);print(json.dumps({k:metrics[k] for k in ['task','status','accepted','actual_successful_native_cases','ordinary_unique_Rust','MVP_complete']}))
if __name__=='__main__':main()
