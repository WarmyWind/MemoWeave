from pathlib import Path
import json
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/und-contract-tests-final.log').read_text(encoding='utf8');assert '3 passed; 0 failed' in raw and 'FAILED' not in raw
dest=ROOT/'docs/交付记录/UND-001/evidence';dest.mkdir(parents=True,exist_ok=True)
(dest/'tests.log').write_text('cargo test -p memoweave-understanding\nRepeated upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n',encoding='utf8')
dest=ROOT/'specs/understanding';dest.mkdir(parents=True,exist_ok=True)
for kind in ('work-events','context'):
    result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p','memoweave-understanding','--bin','understanding-schema','--',kind],cwd=ROOT,capture_output=True);assert result.returncode==0;json.loads(result.stdout);(dest/(kind+'.schema.json')).write_text(result.stdout.decode('utf8'),encoding='utf8')
