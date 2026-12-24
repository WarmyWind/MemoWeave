"""Register UND's owned observation/episode/thread persistence."""
import json
from pathlib import Path
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
for relative in ('specs/common/module-registry.json','docs/任务卡/_data/registry.json'):
 p=ROOT/relative;data=json.loads(p.read_text(encoding='utf8'));modules=data['modules'];module=modules['UND'] if isinstance(modules,dict) else next(m for m in modules if m['id']=='UND')
 if 'STO' not in module['consumes']:module['consumes'].append('STO')
 p.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
subprocess.run([sys.executable,str(ROOT/'docs/任务卡/tools/render.py')],cwd=ROOT,check=True)
