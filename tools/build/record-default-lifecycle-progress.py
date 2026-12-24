"""Freeze actual default Root lifecycle composition; never assert MVP readiness."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/OPS/evidence-progress/default-lifecycle'
def clean(name):
    return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in s and 'linker stdout:' not in s)+'\n'
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
logs={name:clean(src) for name,src in {
    'tests.log':'default-root-final-tests.log','scope-tests.log':'default-root-scope-tests.log',
    'clippy.log':'default-root-final-clippy.log','native-build.log':'default-root-native-build.log',
    'native-tests.log':'default-root-native-tests.log','policy-journal-fault.log':'policy-deletion-adoption-fault-tests.log',
    'initial-preview-epoch-failure.log':'default-full-cold-delete-tests.log',
}.items()}
for name,log in logs.items():
    if name.startswith('initial-'):continue
    assert 'test result: FAILED' not in log and '\nerror:' not in log and 'error[' not in log,name
assert 'Finished' in logs['clippy.log']
native=json.loads((ROOT/'artifacts/desktop/desktop-root-native.json').read_text(encoding='utf8'))
assert len(native['checks'])==7 and all(c['passed'] for c in native['checks']) and not native['page_errors']
assert native['binary_sha256']==sha(ROOT/native['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout
assert not json.loads(boundary)['errors']
OUT.mkdir(parents=True,exist_ok=True)
for name,log in logs.items():(OUT/name).write_text(log,encoding='utf8')
(OUT/'native.json').write_text(json.dumps(native,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
(OUT/'boundaries.json').write_text(boundary,encoding='utf8')
for name in ['desktop-root-native-timeline.png','desktop-root-native-settings.png','desktop-root-native-recovery.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
paths=['crates/app-runtime/src/'+p for p in ['desktop_root.rs','desktop_modules.rs','lifecycle_authority.rs','cleanup_scope.rs','lifecycle_registry.rs','lib.rs']]+['crates/app-runtime/tests/'+p for p in ['desktop_bootstrap.rs','lifecycle_authority.rs','lifecycle_registry.rs']]+['crates/policy/src/snapshots.rs','crates/policy/tests/persistence.rs','specs/operations/default-desktop.md','specs/operations/lifecycle-registry.md','evals/modules/UIW/desktop-root-native.cjs']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
passed=sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log'])))
result={'ordinary_test_executions':passed,'native_checks':7,'startup_sample_ms':native['first_native_startup_ms'],'lifecycle_owners':9,'all_controllers_registered':False,'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8')
print(json.dumps(result))
