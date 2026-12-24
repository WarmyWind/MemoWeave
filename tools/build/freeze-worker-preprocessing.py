"""Bind installed candidates to the actual local operator/template implementation."""
from pathlib import Path
import hashlib
import json
ROOT=Path(__file__).resolve().parents[2]
files=[ROOT/'workers/inference/host/worker.py',ROOT/'workers/inference/host/broker.py']
digest=hashlib.sha256(b'\0'.join(p.read_bytes() for p in files)).hexdigest()
dest=ROOT/'specs/models/deployed-candidates';dest.mkdir(parents=True,exist_ok=True)
for name in ('vad','asr','speaker','ocr','embedding','understanding'):
    path=ROOT/'data/models'/name/'manifest.json'
    manifest=json.loads(path.read_text(encoding='utf8'))
    manifest['preprocessing_revision']='local-worker-v1-sha256:'+digest
    if name=='understanding':manifest['max_input_tokens']=16384
    text=json.dumps(manifest,ensure_ascii=False,indent=2)+'\n'
    path.write_text(text,encoding='utf8');(dest/(name+'.json')).write_text(text,encoding='utf8')
print(json.dumps({'bound_worker_revision':digest,'candidates':6,'quality_freeze':'pending MDL-004'}))
