"""Register IDN's owned persistence and explicit biometric scope dependencies."""
import json
from pathlib import Path
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
for relative in ('specs/common/module-registry.json','docs/任务卡/_data/registry.json'):
 p=ROOT/relative;data=json.loads(p.read_text(encoding='utf8'))
 module=data['modules']['IDN'] if isinstance(data['modules'],dict) else next(m for m in data['modules'] if m['id']=='IDN')
 for dependency in ('POL','STO'):
  if dependency not in module['consumes']:module['consumes'].append(dependency)
 p.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
subprocess.run([sys.executable,str(ROOT/'docs/任务卡/tools/render.py')],cwd=ROOT,check=True)
