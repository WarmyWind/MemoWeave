"""Download the primary AISHELL-4 test archive; never extract arbitrary tar paths.

The publisher does not supply a SHA-256 at this endpoint. Record a local digest
after TLS transfer and tar validation; this is not a publisher signature.
"""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import tarfile
import time
import urllib.request
import truststore
truststore.inject_into_ssl()

ROOT=Path(__file__).resolve().parents[3]
URL='https://openslr.elda.org/resources/111/test.tar.gz'
SIZE=5241010904
CHUNK=64<<20
DEST=ROOT/'data/public/raw/aishell4'

def sha(path):
    h=hashlib.sha256()
    with path.open('rb') as f:
        for data in iter(lambda:f.read(4<<20),b''):h.update(data)
    return h.hexdigest()

def part(index):
    start=index*CHUNK;end=min(SIZE,start+CHUNK)-1
    path=DEST/'parts'/f'{index:04d}.part'
    if path.exists() and path.stat().st_size==end-start+1:return path
    for attempt in range(4):
        try:
            request=urllib.request.Request(URL,headers={'Range':f'bytes={start}-{end}','User-Agent':'MemoWeave-public-eval/1'})
            with urllib.request.urlopen(request,timeout=90) as response,path.with_suffix('.partial').open('wb') as output:
                if response.status!=206 or response.headers.get('Content-Range')!=f'bytes {start}-{end}/{SIZE}':raise ValueError('range_mismatch')
                while data:=response.read(4<<20):output.write(data)
            if path.with_suffix('.partial').stat().st_size!=end-start+1:raise ValueError('size_mismatch')
            path.with_suffix('.partial').replace(path)
            print(json.dumps({'part':index,'bytes':end-start+1}),flush=True)
            return path
        except Exception:
            if attempt==3:raise
            time.sleep(1+attempt)

def main():
    DEST.mkdir(parents=True,exist_ok=True);(DEST/'parts').mkdir(exist_ok=True)
    archive=DEST/'test.tar.gz'
    if not archive.exists():
        with ThreadPoolExecutor(max_workers=6) as pool:parts=list(pool.map(part,range((SIZE+CHUNK-1)//CHUNK)))
        with archive.with_suffix('.partial').open('wb') as output:
            for path in parts:
                with path.open('rb') as input:
                    while data:=input.read(4<<20):output.write(data)
        archive.with_suffix('.partial').replace(archive)
    if archive.stat().st_size!=SIZE:raise ValueError('archive_size')
    entries=[]
    with tarfile.open(archive,'r:gz') as tar:
        for member in tar:
            entries.append({'name':member.name,'bytes':member.size,'file':member.isfile()})
            if member.isfile() and member.name.lower().endswith(('.textgrid','.txt','.md')) and member.size<=4<<20:
                # Flatten only annotation basenames; no archive filesystem paths.
                name=Path(member.name).name
                if not name or name in ('.','..'):raise ValueError('annotation_name')
                target=DEST/'annotations'/name;target.parent.mkdir(exist_ok=True)
                raw=tar.extractfile(member).read()
                if target.exists() and target.read_bytes()!=raw:raise ValueError('duplicate_annotation_name')
                target.write_bytes(raw)
    (DEST/'archive-inventory.json').write_text(json.dumps(entries,indent=2)+'\n',encoding='utf8')
    report={'schema_version':1,'url':URL,'publisher':'Beijing Shell Shell Technology Co.,Ltd / OpenSLR111','downloaded_at':datetime.now(timezone.utc).isoformat(),'bytes':SIZE,'sha256':sha(archive),'publisher_digest':None,'license':'CC-BY-SA-4.0 per OpenSLR; publisher page previously described CC-BY-NC-SA-4.0; use noncommercial local evaluation only, no raw redistribution','original_occurred_at':None,'entries':len(entries)}
    (ROOT/'evals/fixtures/public/aishell4.lock.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps(report,ensure_ascii=False),flush=True)

if __name__=='__main__':main()
