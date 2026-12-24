"""Explicit pinned local tools/models for corpus and desktop validation."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import sys
import urllib.request
import truststore
truststore.inject_into_ssl()
ROOT=Path(__file__).resolve().parents[2]

def sha(path):
    h=hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda:stream.read(4*1024*1024),b''):h.update(block)
    return h.hexdigest()
def fetch(url,path,expected=None,size=None):
    path.parent.mkdir(parents=True,exist_ok=True)
    if path.exists() and (not size or path.stat().st_size==size) and expected and sha(path)==expected:return
    temp=path.with_suffix(path.suffix+'.partial')
    request=urllib.request.Request(url,headers={'User-Agent':'MemoWeave-development-validation/0.1'})
    with urllib.request.urlopen(request,timeout=90) as response,temp.open('wb') as output:
        while block:=response.read(4*1024*1024):output.write(block)
    if size and temp.stat().st_size!=size:raise RuntimeError('asset length mismatch')
    if expected and sha(temp)!=expected:raise RuntimeError('asset SHA256 mismatch')
    temp.replace(path)

def whisper():
    repo='csukuangfj/sherpa-onnx-whisper-small';revision='8f3c18b358db4d1f2fc1eae49d75cd20989e4309'
    with urllib.request.urlopen(f'https://huggingface.co/api/models/{repo}/revision/{revision}?blobs=true',timeout=60) as response:metadata=json.load(response)
    dest=ROOT/'data/models/whisper-small';files=[]
    for info in metadata['siblings']:
        name=info['rfilename']
        if name not in ('small-encoder.int8.onnx','small-decoder.int8.onnx','small-tokens.txt'):continue
        expected=info.get('lfs',{}).get('sha256');size=info.get('size')
        path=dest/name;fetch(f'https://huggingface.co/{repo}/resolve/{revision}/{name}',path,expected,size)
        files.append({'path':name,'sha256':sha(path),'bytes':path.stat().st_size});print(json.dumps({'downloaded':name,'bytes':path.stat().st_size}),flush=True)
    assert len(files)==3
    with urllib.request.urlopen('https://api.github.com/repos/openai/whisper/commits?path=LICENSE&per_page=1',timeout=60) as response:license_commit=json.load(response)[0]['sha']
    license_url=f'https://raw.githubusercontent.com/openai/whisper/{license_commit}/LICENSE';fetch(license_url,dest/'PUBLISHER_LICENSE.txt')
    manifest={'schema_version':1,'candidate':'Whisper small multilingual INT8 ONNX','capability':'asr','source_url':f'https://huggingface.co/{repo}/tree/{revision}','revision':revision,'files':files,'license':{'identifier':'MIT','source':license_url,'notice_sha256':sha(dest/'PUBLISHER_LICENSE.txt')},'status':'SPC-001 comparison only; not selected for production','local_only':True}
    (dest/'comparison-manifest.json').write_text(json.dumps(manifest,indent=2)+'\n',encoding='utf8')
    lock=ROOT/'specs/models/comparison-candidates';lock.mkdir(parents=True,exist_ok=True);(lock/'whisper-small.json').write_text(json.dumps(manifest,indent=2)+'\n',encoding='utf8')

def libreoffice():
    version='26.8.3';filename=f'LibreOffice_{version}_Win_x86-64.msi';expected='0e6918c273eabbdbbd800ee0dacbbf130a14c13c2e4cec861b06dd59e015bf94'
    url=f'https://download.documentfoundation.org/libreoffice/stable/{version}/win/x86_64/{filename}'
    cache=ROOT/'.tools/downloads'/filename;fetch(url,cache,expected,376311808)
    dest=(ROOT/'.tools'/('libreoffice-'+version)).resolve();tools_root=(ROOT/'.tools').resolve()
    if not dest.is_relative_to(tools_root):raise RuntimeError('invalid administrative-image directory')
    dest.mkdir(parents=True,exist_ok=True)
    existing=list(dest.rglob('soffice.exe'))
    if not existing:
        log=ROOT/'.local/libreoffice-admin-image.log';log.parent.mkdir(parents=True,exist_ok=True)
        result=subprocess.run(['msiexec.exe','/a',str(cache),'/qn','TARGETDIR='+str(dest),'/L*V',str(log)],creationflags=subprocess.CREATE_NO_WINDOW,timeout=600)
        if result.returncode not in (0,3010):raise RuntimeError('LibreOffice administrative image failed: '+str(result.returncode))
        existing=list(dest.rglob('soffice.exe'))
    if len(existing)!=1:raise RuntimeError('LibreOffice binary unavailable/ambiguous')
    print(json.dumps({'tool':'LibreOffice Writer','version':version,'binary':str(existing[0].relative_to(ROOT)),'sha256':expected,'installation':'project administrative image; not a system product installation'}),flush=True)

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8');parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('asset',choices=['whisper','libreoffice']);args=parser.parse_args()
    whisper() if args.asset=='whisper' else libreoffice()
