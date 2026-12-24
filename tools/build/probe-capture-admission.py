"""Run the production capture admission tests without the full Root harness."""
import argparse
from datetime import datetime, timezone, timedelta
import hashlib
import json
from pathlib import Path
import subprocess
from run import environment

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--attempt', required=True)
    args = parser.parse_args()
    assert args.attempt and len(args.attempt) <= 64 and all(c.isascii() and (c.isalnum() or c == '-') for c in args.attempt)
    folder = ROOT / '.local' / ('pol004-capture-admission-' + args.attempt)
    assert not folder.exists(), 'retain previous observations'
    folder.mkdir()
    env = environment()
    command = ['cargo','build','--lib','-p','memoweave-desktop-api','-p','memoweave-ingestion','-p','memoweave-policy','--message-format=json','-j','1',
               '--config','profile.dev.package.memoweave-desktop-api.debug=0','--config','profile.dev.package.memoweave-desktop-api.codegen-units=256']
    build = subprocess.run(command, cwd=ROOT, env=env, capture_output=True)
    (folder / 'dependencies.log').write_bytes(build.stderr)
    (folder / 'dependencies.jsonl').write_bytes(build.stdout)
    if build.returncode:
        raise SystemExit(build.returncode)
    wanted = {'memoweave_domain','memoweave_policy','memoweave_ingestion','memoweave_desktop_api','sha2','serde_json','chrono','thiserror'}
    externs = {}
    for line in build.stdout.decode('utf-8').splitlines():
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError:
            continue
        name = artifact.get('target',{}).get('name')
        if artifact.get('reason') == 'compiler-artifact' and name in wanted:
            libs = [Path(p) for p in artifact['filenames'] if p.endswith('.rlib')]
            if libs:
                assert len(libs) == 1
                externs[name] = libs[0]
    assert set(externs) == wanted, sorted(wanted - set(externs))
    binary = folder / 'capture-admission.exe'
    command = ['rustc','--edition=2024','--test','evals/modules/POL/capture-admission.rs','-o',str(binary),'-L','dependency=target/debug/deps','-C','debuginfo=0','-A','dead_code']
    for name,file in sorted(externs.items()):
        command += ['--extern',('memoweave_desktop' if name=='memoweave_desktop_api' else name)+'='+str(file)]
    with (folder / 'build.log').open('w',encoding='utf-8') as output:
        code = subprocess.call(command,cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
    if code:
        raise SystemExit(code)
    with (folder / 'tests.log').open('w',encoding='utf-8') as output:
        code = subprocess.call([str(binary),'--nocapture'],cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
    paths = ['crates/app-runtime/src/desktop_capture_admission.rs','crates/app-runtime/src/work_registry.rs','crates/app-runtime/src/question_source.rs','evals/modules/POL/capture-admission.rs','tools/build/probe-capture-admission.py','Cargo.lock']
    metrics = {'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'passed':code==0,
               'scope':'three production CaptureAdmission functional tests and one software metadata microbenchmark; compiled with actual RootWorkRegistry; no full Root/device/model run',
               'MVP_complete':False,'task_accepted':False,
               'source_sha256':{p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},
               'dependency_sha256':{name:hashlib.sha256(p.read_bytes()).hexdigest() for name,p in externs.items()}}
    (folder/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf-8')
    print(json.dumps({'folder':str(folder.relative_to(ROOT)),'passed':code==0,'task_accepted':False}))
    raise SystemExit(code)


if __name__ == '__main__':
    main()
