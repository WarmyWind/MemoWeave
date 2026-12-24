"""Deploy pinned build prerequisites and VAD/speaker assets from their official publishers."""
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import sys
import urllib.request
import zipfile
import truststore
truststore.inject_into_ssl()

ROOT=Path(__file__).resolve().parents[2]
ASSETS={
    'perl':{'url':'https://github.com/StrawberryPerl/Perl-Dist-Strawberry/releases/download/SP_54231_64bit/strawberry-perl-5.42.3.1-64bit-portable.zip','sha256':'6a081a811781c30aca51dbc036afd93092af91e3297901f02c17043795a10690','destination':'.tools/perl','license':'Perl Artistic/GPL; distribution component notices retained'},
    'vad':{'url':'https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx','sha256':'9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6','destination':'data/models/vad','license':'MIT; Silero VAD, k2-fsa ONNX conversion'},
    'speaker':{'url':'https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx','destination':'data/models/speaker','license':'Release license review pending; check original ModelScope weight card before redistribution'},
}

def digest(path):
    h=hashlib.sha256()
    with path.open('rb') as f:
        for b in iter(lambda:f.read(4<<20),b''):h.update(b)
    return h.hexdigest()

for name in sys.argv[1:]:
    spec=ASSETS[name];filename=spec['url'].rsplit('/',1)[-1]
    path=ROOT/'.tools/downloads'/filename
    if not path.exists() or (spec.get('sha256') and digest(path)!=spec['sha256']):
        part=path.with_suffix('.partial')
        with urllib.request.urlopen(spec['url'],timeout=120) as r,part.open('wb') as out:
            while b:=r.read(4<<20):out.write(b)
        if spec.get('sha256') and digest(part)!=spec['sha256']:raise RuntimeError('Checksum mismatch: '+name)
        part.replace(path)
    target=ROOT/spec['destination'];target.mkdir(parents=True,exist_ok=True)
    if name=='perl':
        with zipfile.ZipFile(path) as z:
            for entry in z.infolist():
                if not (target/entry.filename).resolve().is_relative_to(target.resolve()):raise RuntimeError('Unsafe archive path')
            z.extractall(target)
    else:
        import shutil
        shutil.copyfile(path,target/filename)
        manifest={**spec,'schema_version':1,'downloaded_at':datetime.now(timezone.utc).isoformat(),'state':'downloaded_pending_validation','files':[{'path':filename,'bytes':path.stat().st_size,'sha256':digest(path)}]}
        (target/'manifest.json').write_text(json.dumps(manifest,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'downloaded':name,'sha256':digest(path),'bytes':path.stat().st_size}),flush=True)
