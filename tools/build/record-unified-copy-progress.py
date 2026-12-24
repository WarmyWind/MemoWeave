"""Preserve actual dual-adapter file evidence without accepting EXE-006."""
from pathlib import Path
from datetime import datetime,timezone,timedelta
import hashlib,json,re,shutil,uuid
ROOT=Path(__file__).resolve().parents[2]
BASE=ROOT/'artifacts/execution/unified-delivery'
DEST=ROOT/'evals/modules/EXE/evidence-progress/unified-delivery'
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def write(p,o):p.write_text(json.dumps(o,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
def log(name):
    raw=(ROOT/'.local'/name).read_bytes();text=raw.decode('utf-16') if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else raw.decode('utf-8',errors='replace')
    return '\n'.join(x for x in text.splitlines() if len(x)<1400 and not any(s in x for s in ['LNK4099','linker stdout:','libopenssl_sys-']))+'\n'
def main():
    assert not DEST.exists(),'keep original progress evidence'
    pi=read(BASE/'pi-native/metrics.json');ext=read(BASE/'external-current/result.json')
    assert pi['passed'] and not pi['errors'] and pi['input_seal_present'] and pi['actual_file_independently_read'] and pi['no_tool_no_extra_file_receipt']
    assert pi['model']=='gpt-6.1-sol' and not pi['page_errors']
    assert len(ext['verified_files'])==len(ext['registered'])==2 and not ext['externally_delivered']
    for r in ext['verified_files']:
        assert r.get('input_binding_sha256') and sha(BASE/'external-current'/r['leaf_name'])==r['sha256']
    assert sha(BASE/'pi-native/actual-pi-copy.md')==pi['file']['sha256']
    assert '1 passed; 0 failed' in log('1118-exe006-actual-external-2.log')
    assert 'preparation_confirmed_not_sent' in log('1118-exe006-actual-external.log')
    assert 'Finished' in log('1118-exe006-final-strict.log') and 'error:' not in log('1118-exe006-final-strict.log')
    counts=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored',log('1118-exe006-input-tests-2.log'))
    assert sum(int(n) for n,_,_ in counts)==69 and sum(int(n) for _,_,n in counts)==38
    stage=ROOT/'.local'/('exe006-progress-'+uuid.uuid4().hex);stage.mkdir()
    for name in ['pi-native','external-current']:shutil.copytree(BASE/name,stage/name)
    for name in ['current-external-handshake.json','current-external-handshake-under-runner.json']:shutil.copyfile(BASE/name,stage/name)
    names=['1118-exe006-proof-tests.log','1118-exe006-proof-tests-2.log','1118-exe006-pi-file-tests.log','1118-exe006-input-tests-2.log','1118-exe006-final-strict.log','1118-exe006-native-build.log','1118-exe006-actual-external.log','1118-exe006-actual-external-2.log','1118-exe006-current-handshake.log','1118-exe006-actual-pi-native.log','1118-exe006-boundaries.log','1118-exe006-schemas.log','1118-exe006-plan.log']
    for name in names:(stage/name).write_text(log(name),encoding='utf-8')
    paths=['crates/execution/src/copy_proof.rs','crates/execution/src/artifacts.rs','crates/execution/tests/copy_proof.rs','crates/execution/src/lib.rs','crates/app-runtime/src/artifact_registration.rs','crates/app-runtime/src/pi_files.rs','crates/app-runtime/src/pi_query.rs','crates/app-runtime/src/pi_documents.rs','crates/app-runtime/src/pi_windows.rs','crates/app-runtime/src/pi_window_controls.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/tests/artifact_handoff.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','evals/modules/EXE/current-handshake.py','evals/modules/EXE/unified-pi-native.cjs','specs/execution/unified-copy-verification.md','tools/build/record-unified-copy-progress.py']
    write(stage/'source-sha256.json',{n:sha(ROOT/n) for n in paths})
    metrics={'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'task':'EXE-006','status':'in_progress','accepted':False,'MVP_complete':False,'model':'gpt-6.1-sol','actual_Pi_native_verified_files':1,'actual_external_Codex_verified_files':2,'actual_external_SavedCopy_events':2,'actual_Pi_UND_SavedCopy_events':0,'ordinary_unique_Rust_passed':77,'default_ignored_Rust':39,'explicit_actual_external_Rust_functions':1,'ignored_not_run_in_this_increment':38,'native_binary_sha256':read(BASE/'pi-native/input.json')['binary_sha256'],'input_dependencies_sealed_in_both_routes':True,'strict_all_targets':True,'pending':['Connect Pi verified copies to the Root UND SavedCopy publication port, with actual scoped source dependencies and R1 cleanup.','Validate publication failure and withdrawal with real Pi-generated output; never reconstruct expired R1 inputs after the fact.','Freeze final acceptance only after this publication boundary is complete.'],'limits':['Pi file proof and input seal are not claimed as a UND SavedCopy event.','External model input is an explicitly authored public fictional goal; Pi input is an existing real public document.','The first external attempt was confirmed not sent; it is retained separately from the successful model run.','The lower-level proof tests are explicit filesystem/permission/identity controls, not model-quality results.']}
    write(stage/'metrics.json',metrics);DEST.parent.mkdir(parents=True,exist_ok=True);stage.rename(DEST)
    print(json.dumps({k:metrics[k] for k in ['task','status','accepted','ordinary_unique_Rust_passed','actual_Pi_native_verified_files','actual_external_Codex_verified_files','MVP_complete']}))
if __name__=='__main__':main()
