from pathlib import Path
import json
import shutil
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/gate-tests-v2.log').read_text(encoding='utf8')
assert 'FAILED' not in raw and '0 failed' in raw
text='cargo test -p memoweave-memory -p memoweave-ingestion -p memoweave-domain -- --nocapture\nRepetitive upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
for card in ('MEM-003','ING-002'):
    dest=ROOT/'docs/交付记录'/card/'evidence';dest.mkdir(parents=True,exist_ok=True);(dest/'tests.log').write_text(text,encoding='utf8')
for package,binary,kinds,directory in [('memoweave-memory','memory-schema',['claims','proposals'],'memory'),('memoweave-ingestion','ingestion-schema',['source','evidence'],'ingestion')]:
    for kind in kinds:
        result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p',package,'--bin',binary,'--',kind],cwd=ROOT,capture_output=True)
        assert result.returncode==0;json.loads(result.stdout);(ROOT/f'specs/{directory}/{kind}.schema.json').write_text(result.stdout.decode('utf8'),encoding='utf8')
path=ROOT/'docs/任务卡/_data/MEM.json';cards=json.loads(path.read_text(encoding='utf8'));next(card for card in cards if card['id']=='MEM-003')['outputs']=['crates/memory/src/proposal_gate.rs','crates/memory/src/repository.rs'];path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
shutil.copyfile(ROOT/'artifacts/performance/model-manifest-release.json',ROOT/'docs/交付记录/MDL-002/evidence/manifest-verify-release.json')
