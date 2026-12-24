"""Export implementation schemas and copy actual, bounded validation evidence."""
from pathlib import Path
import json
import shutil
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]

def log(source,card,name):
    raw=(ROOT/'.local'/source).read_text(encoding='utf8')
    if 'test result:' in raw:assert '0 failed' in raw and 'FAILED' not in raw
    dest=ROOT/'docs/交付记录'/card/'evidence'/name;dest.parent.mkdir(parents=True,exist_ok=True)
    lines=[line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line]
    dest.write_text('Actual command output; repetitive upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(lines)+'\n',encoding='utf8')

log('provider-tests.log','MDL-002','protocol-tests.log')
log('provider-real-tests-v3.log','MDL-002','real-tests.log')
log('boundaries.log','FND-004','boundaries.log')
for card in ('ING-001','MEM-001'):log('ing-mem-contracts-v2.log',card,'tests.log')
for source,name in [('artifacts/probes/appcontainer/result.json','appcontainer.json'),('artifacts/probes/worker/results.json','operators.json'),('artifacts/probes/worker/faults.json','physical-stop.json')]:
    shutil.copyfile(ROOT/source,ROOT/'docs/交付记录/MDL-002/evidence'/name)
for package,binary,kind,path in [('memoweave-ingestion','ingestion-schema','source','specs/ingestion/source.schema.json'),('memoweave-ingestion','ingestion-schema','evidence','specs/ingestion/evidence.schema.json'),('memoweave-memory','memory-schema','claims','specs/memory/claims.schema.json'),('memoweave-memory','memory-schema','proposals','specs/memory/proposals.schema.json')]:
    dest=ROOT/path;dest.parent.mkdir(parents=True,exist_ok=True)
    result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p',package,'--bin',binary,'--',kind],cwd=ROOT,capture_output=True)
    assert result.returncode==0,result.stderr[-1000:]
    text=result.stdout.decode('utf8');json.loads(text);dest.write_text(text,encoding='utf8')
