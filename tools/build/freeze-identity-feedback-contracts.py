"""Freeze actual Rust-derived identity DTOs, including nullable erased feature."""
from pathlib import Path
import json,subprocess
ROOT=Path(__file__).resolve().parents[2];binary=ROOT/'target/debug/identity-schema.exe'
for arg,name,title in [('enrollment','enrollment','EnrollmentContract'),('revisions','revisions','IdentityRevisionContract'),('voice-control','voice-control','VoiceControlContract')]:
    raw=subprocess.run([str(binary),arg],cwd=ROOT,capture_output=True,check=True).stdout.replace(b'\r\n',b'\n');assert json.loads(raw)['title']==title;(ROOT/'specs/identity'/f'{name}.schema.json').write_bytes(raw)
print('Identity feedback/enrollment schemas frozen from compiled DTOs')
