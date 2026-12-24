"""Freeze the configured GPT-6.1 Sol/Codex OAuth increment without credentials."""
from pathlib import Path
from datetime import datetime
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/MDL/evidence-progress/pi-codex-oauth'
def sha(path):
 h=hashlib.sha256()
 with path.open('rb') as f:
  for b in iter(lambda:f.read(1<<20),b''):h.update(b)
 return h.hexdigest()
def main():
 if OUT.exists():raise SystemExit('Frozen increment exists; record further changes separately.')
 primary=json.loads((ROOT/'artifacts/desktop/codex-oauth-native.json').read_text(encoding='utf8'))
 cold=json.loads((ROOT/'artifacts/desktop/codex-oauth-cold.json').read_text(encoding='utf8'))
 assert len(primary['checks'])==11 and len(cold['checks'])==8 and all(c['passed'] for c in primary['checks']+cold['checks'])
 assert not primary['errors'] and not cold['errors'] and primary['actual_model']==cold['actual_model']=='gpt-6.1-sol'
 assert primary['binary_sha256']==cold['binary_sha256']==sha(ROOT/primary['binary_file'])
 auth=(ROOT/'.local/1115-codex-oauth-unit.log').read_text(encoding='utf8');assert len(re.findall('test result: ok. 4 passed; 0 failed; 0 ignored;',auth))==2
 owner=(ROOT/'.local/1115-codex-oauth-root-regression.log').read_text(encoding='utf8');assert 'test result: ok. 8 passed; 0 failed; 0 ignored;' in owner
 smoke=(ROOT/'.local/1115-codex-oauth-root-smoke.log').read_text(encoding='utf8');results=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;',smoke);assert sum(int(p) for p,_,_ in results)==4 and all(int(f)==0 for _,f,_ in results)
 node=(ROOT/'.local/1115-codex-oauth-node-tests.log').read_text(encoding='utf8');assert '# pass 15' in node and '# fail 0' in node
 for name in ['.local/1115-codex-oauth-clippy-final.log','.local/1115-codex-oauth-native-build.log','.local/1115-codex-oauth-ui-build.log']:
  raw=(ROOT/name).read_text(encoding='utf8');assert ('Finished `dev` profile' in raw or 'built in' in raw) and 'error:' not in raw
 OUT.mkdir(parents=True)
 copies={'artifacts/desktop/codex-oauth-native.json':'native.json','artifacts/desktop/codex-oauth-cold.json':'cold.json','artifacts/models/codex-pi-probe.json':'direct-pi-ai-probe.json','artifacts/desktop/codex-oauth-settings.png':'settings.png','artifacts/desktop/codex-oauth-selected.png':'selected.png','artifacts/desktop/codex-oauth-cold.png':'cold.png','artifacts/desktop/codex-oauth-expired.png':'expired.png','artifacts/desktop/codex-oauth-approved-file.png':'approved-file.png','.local/codex-oauth-first-ui-failure.json':'first-ui-failure.json','.local/codex-oauth-withdrawal-read.json':'withdrawal-read-denial.json','.local/codex-oauth-first-cold-failure.json':'first-cold-failure.json'}
 for source,dest in copies.items():shutil.copyfile(ROOT/source,OUT/dest)
 artifact=cold['metrics']['approved_artifact'];file=(ROOT/primary['binary_file']).parent/'profile/exports'/artifact['name'];assert sha(file)==artifact['sha256'];shutil.copyfile(file,OUT/'approved-fixture.md')
 logs={'.local/1115-codex-oauth-unit.log':'mdl-tests.log','.local/1115-codex-oauth-node-tests.log':'node-tests.log','.local/1115-codex-oauth-root-regression.log':'version-owner-tests.log','.local/1115-codex-oauth-root-smoke.log':'root-smoke.log','.local/1115-codex-oauth-native.log':'native-tests.log','.local/1115-codex-oauth-cold.log':'cold-tests.log','.local/1115-codex-oauth-clippy-final.log':'clippy.log','.local/1115-codex-oauth-ui-build.log':'ui-build.log','.local/1115-codex-oauth-native-build.log':'native-build.log'}
 for source,dest in logs.items():
  raw=(ROOT/source).read_text(encoding='utf8');clean='\n'.join(line for line in raw.splitlines() if not any(w in line for w in ['LNK4099','libopenssl_sys','sqlcipher_mlock','linker stdout:']))+'\n';(OUT/dest).write_text(clean,encoding='utf8')
 files=['crates/model-gateway/src/codex_login.rs','crates/model-gateway/src/llm_settings.rs','crates/model-gateway/src/pi_probe.rs','crates/model-gateway/tests/codex_login.rs','crates/model-gateway/Cargo.toml','crates/agent-host/src/pi_process.rs','crates/app-runtime/src/desktop_llm.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/desktop-api/src/lib.rs','workers/agent/model-routing.mjs','workers/agent/protocol.mjs','workers/agent/host.mjs','workers/agent/probe.mjs','workers/agent/test/model-routing.test.mjs','apps/windows/src/bridge.ts','apps/windows/src/features/settings/LlmSettingsPane.tsx','apps/windows/src/features/chat/BuiltinChatPane.tsx','apps/windows/src/features/chat/ConversationPane.tsx','evals/modules/UIW/codex-oauth-native.cjs','evals/modules/UIW/codex-oauth-cold.cjs','specs/models/pi-runtime.json','tools/build/record-codex-oauth.py']
 (OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in files},indent=2)+'\n',encoding='utf8')
 m=primary['metrics'];metrics={'recorded_at':datetime.now().astimezone().isoformat(),'actual_agent':'builtin_pi','provider':'openai-codex','model':'gpt-6.1-sol','real_authentication_tested':True,'primary_native_checks':11,'cold_and_fault_and_file_checks':8,'rust_mdl_tests':8,'rust_version_owner_tests':8,'rust_root_smoke_tests':4,'root_smoke_ignored':sum(int(i) for _,_,i in results),'node_protocol_tests':15,'strict_clippy_passed':True,'binary_sha256':primary['binary_sha256'],'pending_snapshot_p95_ms':m['pending_snapshot_p95_ms'],'status_during_choice_p95_ms':m['status_during_choice_p95_ms'],'samples_each':30,'selected_resume_single_ms':m['selected_resume_ms'],'cancel_single_ms':m['cancel_ms'],'expiry_single_ms':m['expiry_ms'],'wait_limit_seconds':40,'credentials_copied_to_profile':False,'real_codex_login_file_modified':False,'fallback_to_local_model':False,'negative_login_files_are_controlled_fixtures':True,'approved_file_readback_sha256':artifact['sha256'],'whole_MVP_complete':False,'limits':['Small authored corpus; no general factuality, throughput, or remote latency SLA claim.','API protocol negatives use real SDK against controlled HTTP services; no successful Anthropic account inference claim.','Codex access is read from its current file login; expired credentials require renewal in Codex.','Work-version choice expires at 40 seconds; long suspension/resume remains unavailable.','Current source/permission checks and cancellation are present; per-model-request Core admission is the next AGT-007 increment.']}
 (OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
if __name__=='__main__':main()
