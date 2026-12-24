"""Compile production Root without incremental codegen, then run public tests."""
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
    folder = ROOT / '.local' / ('pol004-default-root-' + args.attempt)
    assert not folder.exists(), 'retain previous observations'
    folder.mkdir()
    env = environment()
    command = ['cargo','build','--lib','-p','memoweave-app-runtime','--message-format=json','-j','1',
               '--config','profile.dev.package.memoweave-app-runtime.debug=0','--config','profile.dev.package.memoweave-app-runtime.codegen-units=256',
               '--config','profile.dev.package.memoweave-app-runtime.incremental=false',
               '--config','profile.dev.package.windows.debug=0','--config','profile.dev.package.windows.codegen-units=256',
               '--config','profile.dev.package.memoweave-desktop-api.debug=0','--config','profile.dev.package.memoweave-desktop-api.codegen-units=256']
    with (folder/'dependencies.log').open('wb') as stderr,(folder/'dependencies.jsonl').open('wb') as stdout:
        code=subprocess.call(command,cwd=ROOT,env=env,stdout=stdout,stderr=stderr)
    if code:
        raise SystemExit(code)
    wanted = {'memoweave_app_runtime','memoweave_domain','memoweave_policy','memoweave_desktop_api','serde_json','tempfile'}
    externs = {}
    for line in (folder/'dependencies.jsonl').read_text(encoding='utf-8').splitlines():
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError:
            continue
        name = artifact.get('target',{}).get('name')
        if artifact.get('reason') == 'compiler-artifact' and name in wanted:
            libs = [Path(p) for p in artifact['filenames'] if p.endswith('.rlib')]
            if libs:
                assert len(libs)==1
                externs[name]=libs[0]
    assert set(externs)==wanted,sorted(wanted-set(externs))
    binary=folder/'default-root-control.exe'
    command=['rustc','--edition=2024','--test','evals/modules/POL/default-root-control.rs','-o',str(binary),'-L','dependency=target/debug/deps','-C','debuginfo=0']
    for name,file in sorted(externs.items()):
        command+=['--extern',('memoweave_desktop' if name=='memoweave_desktop_api' else name)+'='+str(file)]
    with (folder/'build.log').open('w',encoding='utf-8') as output:
        code=subprocess.call(command,cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
    if code:
        raise SystemExit(code)
    with (folder/'tests.log').open('w',encoding='utf-8') as output:
        code=subprocess.call([str(binary),'--nocapture','--test-threads=1'],cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
    paths=['crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_root_capture_control.rs','crates/app-runtime/src/desktop_global_control.rs',
           'crates/app-runtime/src/desktop_root_control.rs','crates/app-runtime/src/desktop_capture_admission.rs',
           'crates/app-runtime/tests/global_control.rs','crates/app-runtime/tests/capture_control.rs',
           'evals/modules/POL/default-root-control.rs','tools/build/probe-default-root-control.py','Cargo.lock']
    metrics={'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'passed':code==0,
             'scope':'six public tests using actual DesktopRoot/protected policy and registry; no GUI/device/model inference claim',
             'MVP_complete':False,'task_accepted':False,
             'source_sha256':{p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},
             'dependency_sha256':{name:hashlib.sha256(p.read_bytes()).hexdigest() for name,p in externs.items()}}
    (folder/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf-8')
    print(json.dumps({'folder':str(folder.relative_to(ROOT)),'passed':code==0,'task_accepted':False}))
    raise SystemExit(code)


if __name__=='__main__':
    main()
