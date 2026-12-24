"""Freeze actual compiled lifecycle preview and technical run journal DTOs."""
import json
import subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
for mode,title in [('retention','RetentionPreview'),('temporary','TemporaryRun')]:
    raw=subprocess.run([str(ROOT/'target/debug/lifecycle-schema.exe'),mode],cwd=ROOT,capture_output=True,check=True).stdout.replace(b'\r\n',b'\n')
    assert json.loads(raw)['title']==title
    (ROOT/f'specs/lifecycle/{mode}.schema.json').write_bytes(raw)
print('Lifecycle retention/temporary DTO schemas frozen')
