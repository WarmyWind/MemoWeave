"""Read-only audit of files that a local source checkpoint could include."""
import json
import hashlib
from pathlib import Path
import re
import subprocess
ROOT=Path(__file__).resolve().parents[2]
result=subprocess.run([str(ROOT/'.tools/mingit/cmd/git.exe'),'ls-files','--cached','--others','--exclude-standard','-z'],cwd=ROOT,check=True,capture_output=True)
files=sorted(set(result.stdout.decode('utf8').strip('\0').split('\0')))
large=[];binaries=[];secret_candidates=[];total=0;authored_fixtures=[]
for name in files:
    file=ROOT/name
    if not file.is_file():continue
    size=file.stat().st_size;total+=size
    if size>2<<20:large.append({'path':name,'bytes':size})
    if name=='design/ui/prototype-v5/assets/sample-voice.wav':
        assert file.read_bytes().startswith(b'RIFF') and size<2<<20
        authored_fixtures.append({'path':name,'bytes':size,'sha256':hashlib.sha256(file.read_bytes()).hexdigest(),'purpose':'Existing UI prototype synthetic playback demo; never used as real ASR quality data.'})
    elif file.suffix.lower() in ('.exe','.dll','.onnx','.gguf','.wav','.flac','.mp3','.msi','.zip','.parquet','.db','.key','.pem','.pfx','.sqlite'):binaries.append(name)
    if file.suffix.lower() in ('.md','.json','.py','.rs','.kt','.ts','.tsx','.toml','.log','.yaml','.yml','.txt'):
        body=file.read_text(encoding='utf8',errors='replace')
        for pattern in (r'\bsk-[A-Za-z0-9_-]{24,}',r'\bgh[pousr]_[A-Za-z0-9]{30,}',r'-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----'):
            for match in re.finditer(pattern,body):secret_candidates.append({'path':name,'line':body[:match.start()].count('\n')+1,'pattern':pattern})
report={'files':len(files),'total_bytes':total,'over_2MiB':large,'unexpected_source_binaries':binaries,'authored_ui_fixture':authored_fixtures,'secret_candidates':secret_candidates,'limits':'Pattern scan only; no credential values are printed. Review paths and licenses before committing. No staging or commit performed.'}
print(json.dumps(report,ensure_ascii=False,indent=2))
if binaries or secret_candidates:raise SystemExit(1)
