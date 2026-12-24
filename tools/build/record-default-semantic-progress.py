"""Freeze this phase's actual default semantic, Codex and native UI evidence."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess,statistics
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/default-semantic'
OUT.mkdir(parents=True,exist_ok=True)
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def read(path):return json.loads((ROOT/path).read_text(encoding='utf8'))
def clean(name):return '\n'.join(line for line in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in line for x in ['LNK4099','sqlcipher_mlock','libopenssl_sys','linker stdout:']))+'\n'
logs={key:clean(value) for key,value in {'tests.log':'default-semantic-tests.log','actual.log':'default-semantic-actual.log','clippy.log':'default-semantic-clippy.log','native-build.log':'default-semantic-native-build.log','native.log':'default-semantic-native.log','native-regression.log':'default-semantic-native-regression.log','browser.log':'default-semantic-browser.log'}.items()}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '2 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log']
actual=read('artifacts/retrieval/default-semantic.json');agent=read('artifacts/retrieval/default-semantic-agent.json');native=read('artifacts/desktop/semantic-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json');test_binary=read('artifacts/retrieval/default-semantic-test-binary.json')
assert actual['actual_local_bge'] and actual['run_only_excluded'] and actual['queries_closed'] and actual['memory_off_denied'] and actual['deleted_source_filtered']
assert actual['receipt']['sources']==2 and len(actual['samples'])==9 and all(s['target_rank']==1 for s in actual['samples'])
assert agent['actual_current_codex'] and agent['actual_local_bge'] and agent['late_component_configuration'] and agent['lexical_hits']==0 and agent['semantic_hits']>0 and agent['question_closed']
for value,n in [(native,5),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name in ['default-semantic-invalid-question-channel.log','default-semantic-deleted-generation.log']:(OUT/name).write_text(clean(name),encoding='utf8')
for name,value in [('actual.json',actual),('agent.json',agent),('native.json',native),('native-regression.json',regression),('browser.json',browser),('actual-test-binary.json',test_binary)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['semantic-native-index.png','semantic-native-memory-off.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/desktop_semantic.rs','crates/app-runtime/src/desktop_semantic_admission.rs','crates/app-runtime/src/question_source.rs','crates/app-runtime/src/chat.rs','crates/app-runtime/src/desktop_modules.rs','crates/app-runtime/src/desktop_context.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_root_agent.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_semantic.rs','crates/app-runtime/tests/cases/context_egress.rs','crates/ingestion/src/source_catalog.rs','crates/ingestion/src/source_store.rs','crates/ingestion/tests/source_store.rs','crates/retrieval/src/semantic.rs','crates/retrieval/tests/semantic.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/settings/SemanticSettingsPane.tsx','evals/modules/UIW/semantic-native.cjs','specs/desktop-ui/ipc-allowlist.json','specs/operations/default-semantic.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
samples=sorted(s['elapsed_ms'] for s in actual['samples'])
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_tests':2,'public_sources':2,'actual_vectors':actual['receipt']['vectors'],'queries':len(samples),'query_p50_ms':statistics.median(samples),'query_max_ms':max(samples),'cold_query_ms':actual['cold_query_ms'],'rebuild_ms':actual['rebuild_ms'],'cancel_ms':actual['cancel_ms'],'agent_end_to_end_ms':agent['elapsed_ms'],'agent_lexical_hits':0,'native_checks':5,'native_regression_checks':9,'browser_checks':7,'native_metrics':native['metrics'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
