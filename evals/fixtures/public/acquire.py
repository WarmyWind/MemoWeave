"""Acquire public engineering work documents/screens and real meeting audio with provenance.

Original times are not inferred from download dates. Playback placement belongs to replay manifests.
Raw material is ignored by git; the source lock and sha256 inventory are reviewable.
"""
from __future__ import annotations
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import sys
import time
from urllib.parse import quote
import urllib.request
import truststore
truststore.inject_into_ssl()

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
RAW = ROOT / 'data/public/raw'
LOCK = HERE / 'sources.lock.json'

def get_json(url):
    req = urllib.request.Request(url, headers={'User-Agent': 'MemoWeave-public-evaluation/0.1'})
    with urllib.request.urlopen(req, timeout=90) as res: return json.load(res)

def github(repo, revision, prefixes, limit_docs, limit_images):
    tree = get_json(f'https://api.github.com/repos/{repo}/git/trees/{revision}?recursive=1')
    if tree.get('truncated'): raise RuntimeError('Truncated GitHub tree')
    result = []
    files = [x for x in tree['tree'] if x['type'] == 'blob' and x['path'].startswith(tuple(prefixes))]
    selected = [x for x in files if x['path'].lower().endswith('.md')][:limit_docs]
    selected += [x for x in files if x['path'].lower().endswith(('.png', '.jpg', '.jpeg')) and x.get('size', 0) < 8_000_000][:limit_images]
    selected += [x for x in tree['tree'] if x['path'] in ('LICENSE', 'LICENSE.md', 'LICENSE.txt')]
    for x in selected:
        p = x['path']; safe = p.replace('#', 'issue-').replace(':', '_')
        result.append({'id': repo.replace('/', '-') + ':' + p, 'url': f'https://raw.githubusercontent.com/{repo}/{revision}/{quote(p)}', 'review_url': f'https://github.com/{repo}/blob/{revision}/{quote(p)}', 'relative_path': repo.replace('/', '-') + '/' + safe, 'kind': 'document' if p.endswith('.md') else ('license' if p.startswith('LICENSE') else 'screen_or_diagram'), 'license': 'MIT', 'attribution': repo + ' contributors', 'source_revision': revision, 'git_blob_sha1': x['sha'], 'original_occurred_at': None})
    return result

def create_lock():
    assets = github('microsoft/PowerToys', '55a250284a4414c0ae172a56d0ccf366c5b2034c', ['doc/specs/'], 16, 10)
    assets += github('microsoft/terminal', 'f6de9e0618015def1c9dda5b82f9d3abf03eb799', ['doc/specs/'], 24, 16)
    root = 'https://groups.inf.ed.ac.uk/ami/'
    assets.append({'id':'ami-annotations', 'url':root+'AMICorpusAnnotations/ami_public_manual_1.6.2.zip', 'relative_path':'ami/ami_public_manual_1.6.2.zip', 'kind':'annotations', 'license':'CC-BY-4.0', 'attribution':'AMI Consortium', 'original_occurred_at':None})
    assets.append({'id':'ami-license', 'url':root+'corpus/license.shtml', 'relative_path':'ami/license.html', 'kind':'license', 'license':'CC-BY-4.0', 'attribution':'AMI Consortium', 'original_occurred_at':None})
    for meeting in ['ES2002a', 'ES2002b', 'ES2003a']:
        channels = ['Headset-'+str(i) for i in range(4)]
        if meeting == 'ES2002a': channels += ['Mix-Headset', 'Array1-01']
        for channel in channels:
            filename=f'{meeting}.{channel}.wav'
            assets.append({'id':'ami-'+filename, 'url':root+f'AMICorpusMirror/amicorpus/{meeting}/audio/{filename}', 'relative_path':'ami/'+filename, 'kind':'meeting_audio', 'license':'CC-BY-4.0', 'attribution':'AMI Consortium', 'meeting_id':meeting, 'channel':channel, 'original_occurred_at':None})
    data = {'schema_version':1, 'created_at':datetime.now(timezone.utc).isoformat(), 'assets':assets, 'note':'AMI is a recorded meeting research corpus; source times remain unknown until annotation evidence is parsed. Screens include screenshots AND diagrams; filter by curated labels before OCR scoring.'}
    LOCK.write_text(json.dumps(data, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    return data

def digest(path):
    h=hashlib.sha256()
    with path.open('rb') as f:
        for b in iter(lambda:f.read(4<<20),b''): h.update(b)
    return h.hexdigest()

def download(asset):
    path=(RAW/asset['relative_path']).resolve()
    if not path.is_relative_to(RAW.resolve()): raise RuntimeError('Unsafe asset path')
    path.parent.mkdir(parents=True,exist_ok=True)
    expected = asset.get('sha256')
    if path.exists() and expected and digest(path)==expected:
        return {**asset,'bytes':path.stat().st_size,'sha256':expected,'cached':True}
    temp=path.with_suffix(path.suffix+'.partial')
    for attempt in range(3):
        try:
            request=urllib.request.Request(asset['url'],headers={'User-Agent':'MemoWeave-public-evaluation/0.1'})
            with urllib.request.urlopen(request,timeout=120) as res, temp.open('wb') as out:
                last_modified=res.headers.get('Last-Modified')
                length=res.headers.get('Content-Length'); count=0
                while b:=res.read(4<<20): out.write(b); count+=len(b)
                if length and count!=int(length): raise RuntimeError('Incomplete download')
            sha=digest(temp)
            if expected and sha!=expected: raise RuntimeError('Source changed: '+asset['id'])
            if asset.get('git_blob_sha1'):
                h=hashlib.sha1();h.update(f'blob {temp.stat().st_size}\0'.encode())
                with temp.open('rb') as f:
                    for b in iter(lambda:f.read(4<<20),b''): h.update(b)
                if h.hexdigest()!=asset['git_blob_sha1']: raise RuntimeError('Git blob mismatch')
            temp.replace(path)
            return {**asset,'bytes':count,'sha256':sha,'http_last_modified':last_modified,'downloaded_at':datetime.now(timezone.utc).isoformat(),'cached':False}
        except Exception:
            if attempt==2: raise
            time.sleep(1+attempt)

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--kind',choices=['all','documents','audio'],default='all')
    args=parser.parse_args()
    lock=json.loads(LOCK.read_text(encoding='utf8')) if LOCK.exists() else create_lock()
    assets=[x for x in lock['assets'] if args.kind=='all' or (args.kind=='audio')==(x['kind'] in ('meeting_audio','annotations') or x['id']=='ami-license')]
    inventory=[];errors=[]
    with ThreadPoolExecutor(max_workers=4) as pool:
        futures={pool.submit(download,a):a['id'] for a in assets}
        for future in as_completed(futures):
            try:
                row=future.result();inventory.append(row)
                print(json.dumps({'asset':row['id'],'bytes':row['bytes']}),flush=True)
            except Exception as exc:
                errors.append({'id':futures[future],'error':str(exc)})
    # Lock first-download content hashes too, so a second acquisition cannot silently replace a source.
    hashes={x['id']:x for x in inventory}
    lock['assets']=[{**x,**({'sha256':hashes[x['id']]['sha256']} if x['id'] in hashes else {})} for x in lock['assets']]
    LOCK.write_text(json.dumps(lock,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    report={'schema_version':1,'assets':sorted(inventory,key=lambda x:x['id']),'errors':errors}
    (HERE/('inventory-'+args.kind+'.json')).write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'downloaded':len(inventory),'errors':len(errors),'bytes':sum(x['bytes'] for x in inventory)}))
    return bool(errors)

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8')
    raise SystemExit(main())
