"""Freeze the exact public Rust procedure contract as JSON Schema."""
from pathlib import Path
import json,subprocess
ROOT=Path(__file__).resolve().parents[2]
dest=ROOT/'specs/procedures';dest.mkdir(parents=True,exist_ok=True)
for name in ['procedure','draft','applicability']:
    process=subprocess.run([str(ROOT/'target/debug/procedure-schema.exe'),name],capture_output=True,check=True,encoding='utf8')
    value=json.loads(process.stdout)
    (dest/(name+'.schema.json')).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
print(json.dumps({'schemas':3,'authority':'crates/procedures/src/contracts.rs','model_input':'draft.schema.json, never procedure authoritative state'}))
