"""Freeze additive data migration schemas; existing event wire schema unchanged."""
from pathlib import Path
import json,subprocess
ROOT=Path(__file__).resolve().parents[2]
for name,path in [('portable-object','specs/common/portable-object.schema.json'),('export-manifest','specs/lifecycle/export-manifest.schema.json'),('export-progress','specs/lifecycle/export-progress.schema.json')]:
    result=subprocess.run([str(ROOT/'target/debug/lifecycle-schema.exe'),name],capture_output=True,text=True,encoding='utf8',check=True)
    (ROOT/path).write_text(json.dumps(json.loads(result.stdout),ensure_ascii=False,indent=2)+'\n',encoding='utf8')
print('3 portable schemas frozen; no existing event schema changed')
