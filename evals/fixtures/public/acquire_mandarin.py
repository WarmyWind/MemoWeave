"""Download a pinned real Mandarin FLEURS validation split; preserve transcripts and attribution."""
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import sys
import urllib.request
import truststore
truststore.inject_into_ssl()
from acquire import download

ROOT=Path(__file__).resolve().parents[3]
HERE=Path(__file__).resolve().parent
lock=HERE/'fleurs.lock.json'
if lock.exists():
    metadata=json.loads(lock.read_text(encoding='utf8'))
else:
    with urllib.request.urlopen('https://huggingface.co/api/datasets/google/fleurs',timeout=60) as res: info=json.load(res)
    metadata={'repo':'google/fleurs','revision':info['sha'],'filename':'parquet-data/cmn_hans_cn/validation-00000-of-00001.parquet','license':'CC-BY-4.0','attribution':'Google FLEURS authors; underlying FLoRes sentences retain their documented attribution','source_url':'https://huggingface.co/datasets/google/fleurs','original_occurred_at':None}
lock.write_text(json.dumps(metadata,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
asset={'id':'fleurs-mandarin-validation','relative_path':'fleurs/'+metadata['filename'],'url':f"https://huggingface.co/datasets/{metadata['repo']}/resolve/{metadata['revision']}/{metadata['filename']}?download=true"}
if metadata.get('sha256'):asset['sha256']=metadata['sha256']
download(asset)
path=ROOT/'data/public/raw'/asset['relative_path']
h=hashlib.sha256()
with path.open('rb') as f:
    for block in iter(lambda:f.read(4<<20),b''):h.update(block)
if metadata.get('sha256') and metadata['sha256']!=h.hexdigest():raise RuntimeError('FLEURS content changed')
metadata.update(sha256=h.hexdigest(),bytes=path.stat().st_size,downloaded_at=datetime.now(timezone.utc).isoformat())
lock.write_text(json.dumps(metadata,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
download({'id':'fleurs-card','relative_path':'fleurs/README.md','url':f"https://huggingface.co/datasets/{metadata['repo']}/resolve/{metadata['revision']}/README.md"})
print(json.dumps({'downloaded':'fleurs-mandarin-validation','bytes':path.stat().st_size}))
