"""Freeze native, versioned memory controls with their actual binary provenance."""
from pathlib import Path
import hashlib,json,re,shutil
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/UIW/evidence-progress/memory-settings'
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
logs={k:clean(v) for k,v in {'module-tests.log':'memory-settings-final-tests.log','settings-current.log':'memory-settings-current-tests.log','clippy.log':'memory-settings-final-clippy.log','native-build.log':'memory-settings-native-build.log','native.log':'memory-settings-native-tests.log','browser.log':'memory-settings-browser.log'}.items()}
for k,s in logs.items():assert 'test result: FAILED' not in s and '\nerror:' not in s and 'error[' not in s,k
assert 'Finished' in logs['clippy.log'] and 'DEFAULT_MEMORY_SETTINGS actual_dpapi=true' in logs['settings-current.log']
native=json.loads((ROOT/'artifacts/desktop/desktop-root-native.json').read_text(encoding='utf8'));assert len(native['checks'])==9 and all(c['passed'] for c in native['checks']) and not native['page_errors']
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
assert native['binary_sha256']==sha(ROOT/native['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
browser=json.loads((ROOT/'artifacts/desktop/shell-browser.json').read_text(encoding='utf8'));assert len(browser['checks'])==7 and all(c['passed'] for c in browser['checks']) and not browser['page_errors']
OUT.mkdir(parents=True,exist_ok=True)
for k,s in logs.items():(OUT/k).write_text(s,encoding='utf8')
for k,v in [('native.json',native),('browser.json',browser)]:(OUT/k).write_text(json.dumps(v,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for k in ['desktop-root-native-memory-enabled.png','desktop-root-native-memory-disabled.png']:shutil.copyfile(ROOT/'artifacts/desktop'/k,OUT/k)
paths=['crates/desktop-api/src/lib.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/work_registry.rs','crates/app-runtime/tests/desktop_settings.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/settings/MemorySettingsPane.tsx','apps/windows/src/features/settings/settings.css','evals/modules/UIW/desktop-root-native.cjs','specs/desktop-ui/ipc-allowlist.json','specs/desktop-ui/memory-settings.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
passed=sum(int(n) for k in ['module-tests.log','settings-current.log'] for n in re.findall(r'test result: ok\. (\d+) passed;',logs[k]))
print(json.dumps({'ordinary_test_executions':passed,'native_checks':len(native['checks']),'browser_demo_checks':7,'MVP_complete':False}))
