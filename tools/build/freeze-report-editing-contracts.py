"""Freeze body/basis/disk-version DTOs; mutable editor and readback authority are not wire inputs."""
from pathlib import Path
import json,subprocess
ROOT=Path(__file__).resolve().parents[2]
for name in ['body-version','basis-version','disk-version']:
    p=subprocess.run([str(ROOT/'target/debug/report-schema.exe'),name],capture_output=True,text=True,encoding='utf8',check=True)
    (ROOT/f'specs/reporting/{name}.schema.json').write_text(json.dumps(json.loads(p.stdout),ensure_ascii=False,indent=2)+'\n',encoding='utf8')
print('3 RPT version DTO schemas frozen; editor/readback have no Deserialize')
