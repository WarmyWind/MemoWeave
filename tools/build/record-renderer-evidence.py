from pathlib import Path
import json
import shutil
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/report-renderer-tests.log').read_text(encoding='utf8');assert '2 passed; 0 failed' in raw and 'FAILED' not in raw
dest=ROOT/'docs/交付记录/RPT-002/evidence';dest.mkdir(parents=True,exist_ok=True)
(dest/'tests.log').write_text('cargo test -p memoweave-reporting --test renderer -- --nocapture\nRepeated upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n',encoding='utf8')
results=json.loads((ROOT/'artifacts/reports/independent-readback.json').read_text(encoding='utf8'));assert len(results)==12 and all(row['passed'] for row in results)
shutil.copyfile(ROOT/'artifacts/reports/independent-readback.json',dest/'independent-readback.json')
path=ROOT/'docs/任务卡/_data/RPT.json';cards=json.loads(path.read_text(encoding='utf8'));next(card for card in cards if card['id']=='RPT-002')['outputs']=['crates/reporting/src/renderer.rs','crates/reporting/tests/renderer.rs','evals/modules/RPT/rendered_documents.py'];path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
