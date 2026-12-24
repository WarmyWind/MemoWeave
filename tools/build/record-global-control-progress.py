"""Freeze the verified POL/UIW increment and every build limitation separately."""
from datetime import datetime, timezone, timedelta
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
DEST = ROOT / 'evals/modules/POL/evidence-progress/global-control-initial'


def main():
    assert not DEST.exists(), 'retain previous immutable evidence'
    focused = ROOT / '.local/pol004-owned-control-initial'
    result = json.loads((focused / 'metrics.json').read_text(encoding='utf-8'))
    assert result['passed'] and not result['task_accepted']
    assert '2 passed; 0 failed' in (focused / 'tests.log').read_text(encoding='utf-8')
    policy = (ROOT / '.local/1118-pol004-policy-all.log').read_text(encoding='utf-8', errors='replace')
    assert 'test dispatch_never_confirms_offline_phone' in policy
    assert 'Finished' in (ROOT / '.local/1118-pol004-strict-2.log').read_text(encoding='utf-8', errors='replace')
    DEST.mkdir(parents=True)
    for name in ['metrics.json', 'tests.log', 'build.log', 'dependencies.log']:
        shutil.copy2(focused / name, DEST / ('focused-' + name))
    logs = ['1118-pol004-fanout-tests.log', '1118-pol004-policy-all.log', '1118-pol004-strict.log',
            '1118-pol004-strict-2.log', '1118-pol004-root-check.log', '1118-pol004-root-check-2.log',
            '1118-pol004-low-memory-check.log', '1118-pol004-root-tests.log', '1118-pol004-root-tests-2.log',
            '1118-pol004-public-root-tests.log', '1118-pol004-public-root-tests-2.log',
            '1118-pol004-native-build.log', '1118-pol004-owned-work-build.log']
    for name in logs:
        body = (ROOT / '.local' / name).read_text(encoding='utf-8', errors='replace')
        cleaned = '\n'.join(line for line in body.splitlines() if len(line) < 1400 and not any(term in line for term in ('LNK4099', 'libopenssl_sys-', 'linker stdout:')))
        (DEST / name).write_text(cleaned + '\n', encoding='utf-8')
    git = str(ROOT / '.tools/mingit/cmd/git.exe')
    names = subprocess.check_output([git, 'ls-files', '--modified', '--others', '--exclude-standard', '-z'], cwd=ROOT).decode('utf-8').split('\0')
    prefixes = ('crates/', 'apps/windows/src/', 'specs/policy/', 'tools/build/', 'evals/modules/POL/owned-work-control.rs')
    sources = {name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest() for name in names if name.startswith(prefixes) and (ROOT / name).is_file()}
    (DEST / 'source-sha256.json').write_text(json.dumps(sources, indent=2) + '\n', encoding='utf-8')
    metrics = {'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(),
               'task': 'POL-004', 'consumer_task': 'UIW-007', 'status': 'in_progress', 'accepted': False,
               'MVP_complete': False, 'ordinary_POL_tests': 33, 'focused_production_registry_tests': 2,
               'strict_all_targets': True, 'frontend_types_and_production_build': True,
               'default_Root_runtime_tests_passed': 0, 'new_native_host_built': False,
               'limits': ['The two focused tests compile actual production work_registry.rs with controlled owned threads; no full Root/device/model inference claim.',
                          'Full Root test compilation failed twice during memory allocation; public Root attempts failed metadata mapping or rlib loading.',
                          'The native GUI host failed with Windows error 1455 (system commit/pagefile capacity). Production libraries do not count as a successful native application.',
                          'The other HD-Player process was not closed and no system pagefile or editor setting was changed.',
                          'Actual Pi/native capture, lock screen, phone transport and full pause/resume UI remain incomplete.',
                          'An earlier focused harness used an incorrect relative source path; its failed build is retained.',
                          'No POL-004/UIW-007 acceptance and no MVP completion.']}
    (DEST / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
