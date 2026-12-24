"""Build a focused production-module test without compiling the full Root test harness."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from datetime import datetime, timezone, timedelta
from run import environment

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--attempt', required=True)
    args = parser.parse_args()
    assert args.attempt and len(args.attempt) <= 64 and all(c.isascii() and (c.isalnum() or c == '-') for c in args.attempt)
    folder = ROOT / '.local' / ('pol004-owned-control-' + args.attempt)
    assert not folder.exists(), 'retain previous observations'
    folder.mkdir()
    env = environment()
    build = subprocess.run(['cargo', 'test', '-p', 'memoweave-policy', '--test', 'control_fanout', '--no-run', '--message-format=json', '-j', '1'], cwd=ROOT, env=env, capture_output=True)
    (folder / 'dependencies.log').write_bytes(build.stderr)
    if build.returncode:
        raise SystemExit(build.returncode)
    wanted = {'memoweave_domain', 'memoweave_policy', 'thiserror'}
    externs = {}
    for line in build.stdout.decode('utf-8').splitlines():
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError:
            continue
        if artifact.get('reason') == 'compiler-artifact' and artifact.get('target', {}).get('name') in wanted:
            name = artifact['target']['name']
            libs = [Path(p) for p in artifact['filenames'] if p.endswith('.rlib')]
            if libs:
                assert len(libs) == 1
                externs[name] = libs[0]
    assert set(externs) == wanted
    binary = folder / 'owned-work-control.exe'
    command = ['rustc', '--edition=2024', '--test', 'evals/modules/POL/owned-work-control.rs', '-o', str(binary), '-L', 'dependency=target/debug/deps', '-C', 'debuginfo=0', '-A', 'dead_code']
    for name, file in sorted(externs.items()):
        command += ['--extern', name + '=' + str(file)]
    with (folder / 'build.log').open('w', encoding='utf-8') as output:
        code = subprocess.call(command, cwd=ROOT, env=env, stdout=output, stderr=subprocess.STDOUT)
    if code:
        raise SystemExit(code)
    with (folder / 'tests.log').open('w', encoding='utf-8') as output:
        code = subprocess.call([str(binary), '--nocapture'], cwd=ROOT, env=env, stdout=output, stderr=subprocess.STDOUT)
    paths = ['crates/app-runtime/src/work_registry.rs', 'evals/modules/POL/owned-work-control.rs', 'Cargo.lock', 'tools/build/probe-owned-work-control.py']
    metrics = {'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(), 'passed': code == 0,
               'scope': 'two focused production work-registry tests; controlled owned threads, no full Root/device/model inference',
               'MVP_complete': False, 'task_accepted': False,
               'source_sha256': {p: hashlib.sha256((ROOT / p).read_bytes()).hexdigest() for p in paths},
               'dependency_sha256': {name: hashlib.sha256(p.read_bytes()).hexdigest() for name, p in externs.items()}}
    (folder / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'folder': str(folder.relative_to(ROOT)), 'passed': code == 0, 'task_accepted': False}))
    raise SystemExit(code)


if __name__ == '__main__':
    main()
