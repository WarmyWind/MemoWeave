"""Accept the IDN module controls while preserving the failed quality gate."""
from pathlib import Path
from datetime import datetime, timezone, timedelta
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/identity/frozen-review'
FINAL = ROOT / 'evals/modules/IDN/evidence/frozen-review'

def read(p): return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p, o): p.write_text(json.dumps(o, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
def log(name):
    raw = (ROOT / '.local' / name).read_bytes()
    value = raw.decode('utf-16') if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else raw.decode('utf-8', errors='replace')
    return '\n'.join(line for line in value.splitlines() if len(line)<1200 and not any(x in line for x in ['LNK4099','linker stdout:','libopenssl_sys-']))+'\n'

def main():
    assert not FINAL.exists(), 'preserve immutable evidence'
    summary = read(BASE / 'summary.json'); lock = read(BASE / 'input-lock.json')
    actual = read(BASE / 'actual-crossday-query.json'); review = read(BASE / 'current-review.json'); lifecycle = read(BASE / 'current-lifecycle.json')
    assert summary['queries']==654 and summary['enrollments']==9
    assert summary['metrics']==summary['original_metrics']
    assert summary['metrics']['correct']==151 and summary['metrics']['known']==294 and summary['metrics']['unknown']==360
    assert summary['metrics']['unknown_false_accepts']==0 and not summary['automatic_identity_production_ready']
    assert not summary['observed_processes_remaining']
    for name,value in lock['files'].items(): assert sha(ROOT/'artifacts/identity/calibration'/name)==value
    assert review['actual_inferences']==20 and not review['initial_person_asserted'] and review['initial_status']=='needs_review'
    assert review['manual_status']=='user_confirmed' and review['late_new_operation_ignored'] and review['enrollment_revisions_and_samples_unchanged']
    assert review['new_inferences_during_manual_controls']==0 and len(review['insufficient_first_profiles'])==3
    assert lifecycle['actual_inferences_before_cleanup']==6 and lifecycle['raw_delete_retained_features']==3 and lifecycle['whole_source_rebuild_remaining_features']==2
    assert lifecycle['feature_erasure_remaining_vectors']==0 and lifecycle['independent_original_still_readable'] and lifecycle['new_inferences_during_controls_and_ten_replays']==0
    ordinary = log('1117-idn005-all-tests.log')
    counts = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', ordinary)
    assert sum(int(n) for n,_,_ in counts)==28 and sum(int(n) for _,_,n in counts)==6
    for name in ['1117-idn005-actual-review.log','1117-idn005-actual-lifecycle.log']:
        assert '1 passed; 0 failed' in log(name)
    assert '1 passed; 0 failed' in (BASE/'actual.log').read_text(encoding='utf-8')
    lint=log('1117-idn005-clippy.log');build=log('1117-idn005-native-build.log')
    assert 'Finished' in lint and 'error:' not in lint and 'Finished' in build and 'error:' not in build
    stage=ROOT/'.local'/('idn005-freeze-'+uuid.uuid4().hex);stage.mkdir()
    for name in ['summary.json','input-lock.json','binary.json','current-review.json','current-lifecycle.json','resources.json']:
        shutil.copyfile(BASE/name,stage/name)
    # Do not export profile.features or raw voice vectors even though the local
    # actual-run artifact retains them for reproducibility.
    sanitized={key:value for key,value in actual.items() if key!='profiles'}
    sanitized['profiles']=[{'profile_id':p['profile_id'],'person':p['person'],'revision':p['revision'],'sample_count':len(p['enrollment_sample_ids']),'space':p['space'],'enabled':p['enabled']} for p in actual['profiles']]
    write(stage/'actual-crossday-metadata.json',sanitized)
    write(stage/'local-private-artifact.json',{'path':'artifacts/identity/frozen-review/actual-crossday-query.json','sha256':sha(BASE/'actual-crossday-query.json'),'vectors_and_pcm_exported':False})
    (stage/'actual-fixed.log').write_text('\n'.join(line for line in (BASE/'actual.log').read_text(encoding='utf-8',errors='replace').splitlines() if len(line)<1200 and 'LNK4099' not in line and 'linker stdout:' not in line)+'\n',encoding='utf-8')
    names=['1117-idn005-review-tests.log','1117-idn005-review-tests-2.log','1117-idn005-all-tests.log','1117-idn005-actual-review.log','1117-idn005-actual-lifecycle.log','1117-idn005-clippy.log','1117-idn005-native-build.log','1117-idn005-boundaries.log','1117-idn005-schemas.log','1117-idn005-schema-build.log']
    for name in names:(stage/name).write_text(log(name),encoding='utf-8')
    shutil.copyfile(ROOT/'evals/modules/IDN/evidence-progress/actual-device-metrics.json',stage/'historical-device-metrics.json')
    shutil.copyfile(ROOT/'specs/identity/enrollment-review.schema.json',stage/'enrollment-review.schema.json')
    paths=['crates/identity/src/enrollment.rs','crates/identity/src/enrollment_review.rs','crates/identity/src/lib.rs','crates/identity/src/open_set.rs','crates/identity/src/bin/identity-schema.rs','crates/identity/tests/enrollment.rs','crates/identity/tests/cases/enrollment_review.rs','crates/identity/tests/cases/actual_review.rs','crates/identity/tests/cases/real_lifecycle.rs','evals/modules/IDN/frozen-review.py','specs/identity/frozen-review.md','specs/identity/enrollment-review.schema.json','tools/build/record-identity-frozen-review.py']
    write(stage/'source-sha256.json',{p:sha(ROOT/p) for p in paths})
    metrics={**summary,'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'task':'IDN-005','status':'done','acceptance_scope':'IDN module review/enrollment/lifecycle contracts and actual local-model/store controls. Native App enrollment/correction GUI remains UIW-003/OPS work. Automatic cross-day/device quality in IDN-003 remains unaccepted.','ordinary_unique_Rust_passed':28,'default_ignored_Rust':6,'explicit_actual_Rust_functions':3,'ignored_not_run_in_this_increment':3,'current_review_actual_inferences':20,'current_lifecycle_actual_inferences':6,'new_inference_during_manual_or_cleanup_controls':0,'native_build_sha256':sha(ROOT/'target/debug/memoweave-desktop.exe'),'strict_workspace_all_targets':True,'biometric_vectors_exported':False,'MVP_complete':False}
    write(stage/'metrics.json',metrics)
    FINAL.parent.mkdir(parents=True,exist_ok=True);stage.rename(FINAL)
    print(json.dumps({k:metrics[k] for k in ['task','status','ordinary_unique_Rust_passed','explicit_actual_Rust_functions','native_build_sha256','MVP_complete']}))

if __name__=='__main__':main()
