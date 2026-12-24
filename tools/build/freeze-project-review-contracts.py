"""Freeze UND's compiled projection/correction DTOs after consumer validation."""
import json
import subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
for mode,title,name in [('', 'WorkEventRecord','outcomes'),('project-reviews','ProjectReviewContract','project-reviews')]:
    raw=subprocess.run([str(ROOT/'target/debug/outcome-schema.exe'),mode],cwd=ROOT,capture_output=True,check=True).stdout.replace(b'\r\n',b'\n')
    assert json.loads(raw)['title']==title
    (ROOT/f'specs/understanding/{name}.schema.json').write_bytes(raw)
print('Actual UND event/project review contracts frozen')
