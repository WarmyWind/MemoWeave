"""Freeze actual default Codex question composition, without accepting whole-app P0 gates."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-chat';OUT.mkdir(parents=True,exist_ok=True)
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'sqlcipher_mlock' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'default-chat-final-ordinary.log','actual-root.log':'default-chat-actual.log','clippy.log':'default-chat-final-clippy.log','native-build.log':'default-chat-native-build.log','native.log':'default-chat-native.log','native-regression.log':'default-chat-native-regression.log','browser.log':'default-chat-browser.log'}.items()}
for k,v in logs.items():assert 'test result: FAILED' not in v and 'error[' not in v and '\nerror:' not in v,k
assert '1 passed; 0 failed' in logs['actual-root.log'] and 'Finished' in logs['clippy.log']
read=lambda p:json.loads((ROOT/p).read_text(encoding='utf8'));sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
native=read('artifacts/desktop/desktop-chat-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');actual=read('artifacts/desktop/default-chat.json')
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
assert actual['actual_default_root'] and actual['actual_installed_codex'] and actual['actual_local_vocabulary'] and not actual['question_input_persisted'] and actual['same_id_no_second_charge'] and actual['revoke_cleared_answer']
for k,v in logs.items():(OUT/k).write_text(v,encoding='utf8')
for k,v in [('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-root.json',actual)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['desktop-chat-native-configured.png','desktop-chat-native-answer.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/chat.rs','crates/app-runtime/src/desktop_agent.rs','crates/app-runtime/src/desktop_context.rs','crates/app-runtime/src/desktop_root_agent.rs','crates/app-runtime/src/desktop_modules.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/temporary_runs.rs','crates/app-runtime/src/work_registry.rs','crates/app-runtime/tests/desktop_chat.rs','crates/app-runtime/tests/cases/context_egress.rs','crates/desktop-api/src/lib.rs','workers/execution/handshake.py','apps/windows/src/bridge.ts','apps/windows/src/features/settings/AgentSettingsPane.tsx','apps/windows/src/main.tsx','evals/modules/UIW/desktop-chat-native.cjs','specs/operations/default-agent.md','specs/desktop-ui/ipc-allowlist.json']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
test=ROOT/'target/debug/deps/desktop_chat-b0986eefffe82fb2.exe';assert test.exists();(OUT/'binary-provenance.json').write_text(json.dumps({'native_sha256':native['binary_sha256'],'final_ordinary_test_executable':test.relative_to(ROOT).as_posix(),'final_ordinary_test_executable_sha256':sha(test),'earlier_actual_test_executable_hash_retained':False,'actual_root_log_precedes_async_startup_refactor':True,'final_native_exercises_async_configuration':True},indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_questions':1,'actual_native_questions':1,'native_checks':6,'native_regression_checks':9,'browser_demo_checks':7,**native['metrics'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8');print(json.dumps(metrics))
