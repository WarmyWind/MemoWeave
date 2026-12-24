"""Record this implementation's reproducible queue checks (no generated performance claims)."""
from pathlib import Path
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[2]
dest=ROOT/'docs/交付记录/STO-004/evidence'
dest.mkdir(parents=True,exist_ok=True)
raw=(ROOT/'.local/jobs-tests-v2.log').read_text(encoding='utf8')
assert '7 passed; 0 failed' in raw
# MSVC's absent upstream OpenSSL debug PDB warning repeats on one enormous line.
lines=[x for x in raw.splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x]
(dest/'tests.log').write_text('Command: cargo test -p memoweave-job-runtime -- --nocapture\nOpenSSL upstream debug PDB unavailable (LNK4099); repetitive linker diagnostics omitted.\n'+'\n'.join(lines)+'\n',encoding='utf8')
(ROOT/'specs/storage').mkdir(parents=True,exist_ok=True)
with (ROOT/'specs/storage/job-state.schema.json').open('w',encoding='utf8') as out:
    result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p','memoweave-job-runtime','--bin','export-job-schema'],cwd=ROOT,stdout=out,stderr=subprocess.PIPE)
assert result.returncode==0,result.stderr.decode('utf8',errors='replace')[-2000:]
