from pathlib import Path
import json
import sys
import subprocess
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/ing-store-tests-final.log').read_text(encoding='utf8')
assert '6 passed; 0 failed' in raw and 'FAILED' not in raw
dest=ROOT/'docs/交付记录/ING-002/evidence';dest.mkdir(parents=True,exist_ok=True)
(dest/'tests.log').write_text('cargo test -p memoweave-ingestion -- --nocapture\nRepetitive upstream OpenSSL debug PDB diagnostics omitted.\n'+'\n'.join(x for x in raw.splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n',encoding='utf8')
for kind in ('source','evidence'):
    output=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p','memoweave-ingestion','--bin','ingestion-schema','--',kind],cwd=ROOT,capture_output=True)
    assert output.returncode==0;json.loads(output.stdout)
    (ROOT/f'specs/ingestion/{kind}.schema.json').write_text(output.stdout.decode('utf8'),encoding='utf8')
path=ROOT/'docs/任务卡/_data/ING.json';cards=json.loads(path.read_text(encoding='utf8'))
next(card for card in cards if card['id']=='ING-002')['outputs']=['crates/ingestion/src/source_store.rs','crates/ingestion/src/contracts.rs']
path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
