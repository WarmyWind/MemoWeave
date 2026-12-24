"""Freeze installed parser code, native libraries and PDFium disabled features."""
import hashlib
import importlib
import importlib.metadata
import json
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parents[2]
SITE=ROOT/'.venv/Lib/site-packages'
def main():
 from pypdfium2.version import PDFIUM_INFO
 assert not set(PDFIUM_INFO.flags)&{'V8','XFA'}
 files=[]
 for name in ('workers/import/worker.py','workers/import/broker.py','workers/inference/host/winbox.py','specs/ingestion/format-limits.json','workers/import/dependencies.lock.json'):
  files.append(('workspace',ROOT/name))
 for package in ('av','pypdfium2','pypdfium2_raw','PIL','lxml'):
  folder=Path(importlib.import_module(package).__file__).parent
  for path in sorted(folder.rglob('*')):
   if path.is_file() and path.suffix.lower() in ('.py','.pyd','.dll','.json'):files.append(('site_packages',path))
 for path in sorted((SITE/'av.libs').glob('*.dll')):files.append(('site_packages',path))
 files.extend([('base_python',Path(sys.base_prefix)/'python.exe'),('base_python',Path(sys.base_prefix)/'python311.dll')])
 roots={'workspace':ROOT,'site_packages':SITE,'base_python':Path(sys.base_prefix)}
 entries=[{'root':root,'path':path.relative_to(roots[root]).as_posix(),'bytes':path.stat().st_size,'sha256':hashlib.sha256(path.read_bytes()).hexdigest()} for root,path in sorted(set(files),key=lambda x:(x[0],str(x[1]))) ]
 record={'schema_version':1,'protocol_version':1,'host_control_version':1,'trust_domain':'Imports','pdfium_version':str(PDFIUM_INFO),'pdfium_v8_enabled':False,'pdfium_xfa_enabled':False,'packages':{name:importlib.metadata.version(name) for name in ('av','pypdfium2','Pillow','lxml')},'files':entries,'source_references':['https://pypi.org/project/av/16.1.0/','https://pypi.org/project/pypdfium2/5.15.2/','https://github.com/pypdfium2-team/pypdfium2#javascriptxfa-builds']}
 dest=ROOT/'specs/ingestion/import-runtime.json';dest.write_text(json.dumps(record,ensure_ascii=False,indent=2)+'\n',encoding='utf8',newline='\n')
 print(json.dumps({'files':len(entries),'total_bytes':sum(e['bytes'] for e in entries),'pdfium_v8':False,'pdfium_xfa':False,'manifest_sha256':hashlib.sha256(dest.read_bytes()).hexdigest()}))
if __name__=='__main__':main()
