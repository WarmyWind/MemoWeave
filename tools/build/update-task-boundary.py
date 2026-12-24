"""Record source/permission ports used directly by task candidates, without reverse edges."""
from pathlib import Path
import json
ROOT=Path(__file__).resolve().parents[2]
registry=ROOT/'specs/common/module-registry.json';data=json.loads(registry.read_text(encoding='utf8'))
dependencies=['FND','STO','MEM','UND','ING','POL'];data['modules']['TSK']['consumes']=dependencies
registry.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
plan=ROOT/'docs/任务卡/_data/registry.json';data=json.loads(plan.read_text(encoding='utf8'));next(module for module in data['modules'] if module['id']=='TSK')['consumes']=dependencies;plan.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
path=ROOT/'docs/任务卡/_data/TSK.json';cards=json.loads(path.read_text(encoding='utf8'));card=next(card for card in cards if card['id']=='TSK-001')
for dependency in ['ING-001','POL-001']:
    if dependency not in card['deps']:card['deps'].append(dependency)
path.write_text(json.dumps(cards,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
