"""Freeze two available work-app classes without claiming an uninstalled Word probe."""
import json
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parents[2]
path=ROOT/'docs/任务卡/_data/SCR.json'
data=json.loads(path.read_text(encoding='utf8'))
for card in data:
    if card['id']=='SCR-001':
        card['work']=[text.replace('Word标准DOCX','LibreOffice Writer标准DOCX') for text in card['work']]
path.write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
sys.path.insert(0,str(ROOT/'docs/任务卡/tools'))
import render
for target,content in render.generate().items():target.write_text(content,encoding='utf8')
print('SCR-001 supports Writer DOCX + VS Code Markdown; product capability and 2-app/4-state criteria retained.')
