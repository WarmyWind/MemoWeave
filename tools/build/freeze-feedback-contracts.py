"""Freeze the actual compiled public MEM feedback DTOs."""
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
raw = subprocess.run([str(ROOT/'target/debug/memory-schema.exe'), 'feedback'], cwd=ROOT, capture_output=True, check=True).stdout.replace(b'\r\n', b'\n')
assert json.loads(raw)['title'] == 'FeedbackContract'
(ROOT/'specs/memory/feedback.schema.json').write_bytes(raw)
print('MEM feedback contract frozen from compiled DTOs')
