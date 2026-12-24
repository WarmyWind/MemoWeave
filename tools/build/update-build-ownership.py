"""Register the reversible workspace IDE build-directory setting under FND."""
import json
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parents[2]
engineering=ROOT/'specs/common/module-registry.json'
value=json.loads(engineering.read_text(encoding='utf8'))
if '.vscode/' not in value['modules']['FND']['paths']:value['modules']['FND']['paths'].append('.vscode/')
engineering.write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
plan=ROOT/'docs/任务卡/_data/registry.json';value=json.loads(plan.read_text(encoding='utf8'))
for module in value['modules']:
    if module['id']=='FND' and '.vscode/' not in module['paths']:module['paths'].append('.vscode/')
plan.write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
sys.path.insert(0,str(ROOT/'docs/任务卡/tools'))
import render
for path,content in render.generate().items():path.write_text(content,encoding='utf8')
print('FND owns .vscode/; IDE target is isolated from CLI target. No global editor settings modified.')
