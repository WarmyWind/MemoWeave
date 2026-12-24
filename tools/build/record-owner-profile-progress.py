"""Freeze actual native current-user catalog setup and guarded MEM writes."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/owner-profile';OUT.mkdir(parents=True,exist_ok=True)
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'sqlcipher_mlock' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'tests.log':'owner-profile-tests.log','focused-tests.log':'owner-profile-focused-tests.log','clippy.log':'owner-profile-clippy.log','native-build.log':'owner-profile-native-build.log','native.log':'owner-profile-native.log','native-regression.log':'owner-profile-native-regression.log','browser.log':'owner-profile-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and 'error[' not in s and '\nerror:' not in s,k
assert '2 passed; 0 failed' in logs['focused-tests.log'] and 'Finished' in logs['clippy.log']
values={}
for name,path,n in [('native','artifacts/desktop/owner-profile-native.json',5),('native-regression','artifacts/desktop/desktop-root-native.json',9),('browser','artifacts/desktop/shell-browser.json',7)]:
    v=json.loads((ROOT/path).read_text(encoding='utf8'));assert len(v['checks'])==n and all(c['passed'] for c in v['checks']) and not v['page_errors'];values[name]=v
    if name!='browser':assert v['binary_sha256']==sha(ROOT/v['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
    (OUT/(name+'.json')).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
for name in ['owner-profile-native-saved.png','owner-profile-native-cold.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/memory/src/entities.rs','crates/memory/tests/entity_guard.rs','crates/app-runtime/src/desktop_root_owner.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/tests/desktop_owner.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/settings/OwnerProfilePane.tsx','apps/windows/src/features/settings/settings.css','specs/desktop-ui/ipc-allowlist.json','specs/operations/owner-profile.md','evals/modules/UIW/owner-profile-native.cjs']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
metrics={'broad_ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'focused_final_executions':2,'native_checks':5,'native_regression_checks':9,'browser_demo_checks':7,'native_binary_sha256':values['native']['binary_sha256'],'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
