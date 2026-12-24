from pathlib import Path
import json
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/mem-repo-tests-final.log').read_text(encoding='utf8')
assert '4 passed; 0 failed' in raw and 'FAILED' not in raw
dest=ROOT/'docs/交付记录/MEM-002/evidence';dest.mkdir(parents=True,exist_ok=True)
(dest/'tests.log').write_text('cargo test -p memoweave-memory -- --nocapture\nRepetitive upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n',encoding='utf8')
for kind in ('claims','proposals'):
    result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p','memoweave-memory','--bin','memory-schema','--',kind],cwd=ROOT,capture_output=True)
    assert result.returncode==0;json.loads(result.stdout);(ROOT/f'specs/memory/{kind}.schema.json').write_text(result.stdout.decode('utf8'),encoding='utf8')
path=ROOT/'docs/任务卡/_data/MEM.json';cards=json.loads(path.read_text(encoding='utf8'));next(card for card in cards if card['id']=='MEM-002')['outputs']=['crates/memory/src/repository.rs','crates/memory/src/entities.rs','crates/memory/src/lifecycle.rs'];path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
