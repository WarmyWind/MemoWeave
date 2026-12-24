"""FND-001 reproducible build and doctor negative check. Saves actual evidence, not card status."""
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

import doctor
from run import ROOT, environment

def hashes():
    files = list(ROOT.glob('*.md')) + list((ROOT/'design').rglob('*')) + list((ROOT/'archive').rglob('*'))
    return {str(p.relative_to(ROOT)):hashlib.sha256(p.read_bytes()).hexdigest() for p in files if p.is_file()}

def main():
    out=ROOT/'docs/交付记录/FND-001/evidence';out.mkdir(parents=True,exist_ok=True)
    before=hashes();runs=[]
    for i in range(2):
        with (out/f'build-{i+1}.log').open('w',encoding='utf8') as log:
            p=subprocess.run(['cargo','build','--locked','--workspace'],cwd=ROOT,env=environment(),stdout=log,stderr=subprocess.STDOUT)
        runs.append({'command':'cargo build --locked --workspace','exit_code':p.returncode,'log':f'build-{i+1}.log'})
        if p.returncode: raise RuntimeError('Build failed; inspect evidence log')
    with tempfile.TemporaryDirectory(prefix='memoweave-doctor-') as tmp:
        sandbox=Path(tmp);initial=list(sandbox.rglob('*'))
        with patch('subprocess.run',side_effect=AssertionError('Missing-tool doctor must not execute anything')):
            negative=doctor.collect(extra_path='',project_root=sandbox)
        assert all(not entry['available'] for entry in negative['tools'].values())
        assert list(sandbox.rglob('*'))==initial
    (out/'doctor-missing.json').write_text(json.dumps(negative,indent=2)+'\n',encoding='utf8')
    current=doctor.collect()
    (out/'doctor-local.json').write_text(json.dumps(current,indent=2)+'\n',encoding='utf8')
    after=hashes();assert before==after,'Design/archive changed during build'
    (out/'preserved-inputs.json').write_text(json.dumps(before,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    report={'at':datetime.now(timezone.utc).isoformat(),'builds':runs,'missing_environment_read_only':True,'preserved_files':len(before),'toolchain':subprocess.check_output(['rustc','-Vv'],env=environment(),text=True),'native_versions':{'msvc':[p.name for p in (ROOT/'.tools/portable-toolchain/msvc/VC/Tools/MSVC').glob('*')],'windows_sdk':[p.name for p in (ROOT/'.tools/portable-toolchain/msvc/Windows Kits/10/Include').glob('*')]}}
    (out/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'builds':2,'passed':True,'preserved_files':len(before)}))

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8');main()
