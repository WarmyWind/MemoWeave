"""Freeze actual Pi version-use decisions, including the first factual failure."""
from pathlib import Path
from datetime import datetime
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/ING/evidence-progress/version-choice'
def sha(p):
 h=hashlib.sha256()
 with p.open('rb') as stream:
  for b in iter(lambda:stream.read(1<<20),b''):h.update(b)
 return h.hexdigest()
def main():
 if OUT.exists():raise SystemExit('Frozen increment already exists; record later work separately.')
 actual=json.loads((ROOT/'artifacts/desktop/version-choice-native.json').read_text(encoding='utf8'))
 assert len(actual['checks'])==9 and all(c['passed'] for c in actual['checks']) and not actual['errors']
 assert sha(ROOT/actual['binary_file'])==actual['binary_sha256']
 assert actual['model_sha256']=='7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5'
 tests=(ROOT/'.local/1115-version-choice-tests.log').read_text(encoding='utf8');assert 'test result: ok. 8 passed; 0 failed; 0 ignored;' in tests
 cold=(ROOT/'.local/1115-version-choice-root.log').read_text(encoding='utf8');assert 'test result: ok. 1 passed; 0 failed; 0 ignored;' in cold
 regression=(ROOT/'.local/1115-version-choice-regression.log').read_text(encoding='utf8');results=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;',regression);assert len(results)==3 and all(int(f)==0 for _,f,_ in results)
 for source in ['.local/1115-version-choice-clippy.log','.local/1115-version-choice-ui-build.log','.local/1115-version-choice-native-build.log']:
  raw=(ROOT/source).read_text(encoding='utf8');assert ('Finished `dev` profile' in raw or 'built in' in raw) and 'error:' not in raw
 OUT.mkdir(parents=True)
 for source,dest in [('artifacts/desktop/version-choice-native.json','native.json'),('artifacts/desktop/version-choice-pending.png','pending.png'),('artifacts/desktop/version-choice-selected.png','selected.png'),('.local/version-choice-first-failure.json','first-failure.json'),('.local/version-choice-first-failure.png','first-failure.png')]:shutil.copyfile(ROOT/source,OUT/dest)
 logs={'.local/1115-version-choice-tests.log':'owner-tests.log','.local/1115-version-choice-root.log':'root-cold.log','.local/1115-version-choice-regression.log':'regression.log','.local/1115-version-choice-native.log':'native-tests.log','.local/1115-version-choice-clippy.log':'clippy.log','.local/1115-version-choice-ui-build.log':'ui-build.log','.local/1115-version-choice-native-build.log':'native-build.log'}
 for source,dest in logs.items():
  raw=(ROOT/source).read_text(encoding='utf8');clean='\n'.join(line for line in raw.splitlines() if not any(w in line for w in ['LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:']))+'\n';(OUT/dest).write_text(clean,encoding='utf8')
 files=['crates/app-runtime/src/pi_versions.rs','crates/app-runtime/src/pi_versions_tests.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinVersionChoice.tsx','apps/windows/src/features/chat/BuiltinChatPane.tsx','apps/windows/src/features/chat/chat.css','evals/modules/UIW/version-choice-native.cjs','tools/build/record-version-choice.py']
 (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in files},indent=2)+'\n',encoding='utf8')
 m=actual['metrics'];metrics={'recorded_at':datetime.now().astimezone().isoformat(),'owner_tests_passed':8,'owner_tests_use_actual_sqlcipher_blobstore_resolver':True,'owner_tests_parsed_text_is_authored_fixture':True,'actual_root_cold_tests_passed':1,'existing_root_tests_passed':sum(int(p) for p,_,_ in results),'existing_root_tests_ignored':sum(int(i) for _,_,i in results),'native_pi_qwen_checks_passed':9,'binary_sha256':actual['binary_sha256'],'model_sha256':actual['model_sha256'],'pending_snapshot_p95_ms':m['pending_snapshot_p95_ms'],'status_during_choice_p95_ms':m['status_during_choice_p95_ms'],'samples_each':m['pending_samples'],'selected_resume_ms':m['selected_resume_ms'],'cancel_ms':m['cancel_ms'],'expiry_ms':m['expiry_ms'],'work_choice_wait_limit_seconds':40,'maximum_candidate_members':16,'selection_persistent_db_writes':0,'V3_interaction_passed':True,'V2_vendor_file_passed':False,'whole_card_accepted':False,'MVP_complete':False,'limits':['First Qwen answer invented 1000000 yuan when a short RET span omitted the amount; retained as failure.','After a choice, Core resolves actual bounded source text. Passing this corpus is not a general model factuality guarantee.','Choice expires after 40 seconds under the existing 60-second Pi tool budget; longer suspension/resume is not implemented.','At most 16 candidate members; excessive groups fail without choosing a subset.','Small authored corpus, not a large-memory or inference throughput benchmark.']}
 (OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
if __name__=='__main__':main()
