"""Meaningful mutation checks for compatibility and generated artifact drift."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import subprocess
from check_compatibility import changes
from generate import ROOT, outputs

schema=json.loads((ROOT/'specs/common/events.schema.json').read_text(encoding='utf8'))
addition=deepcopy(schema);addition['properties']['optional_note']={'type':'string'}
assert not changes(schema,addition)
remove=deepcopy(schema);remove['properties'].pop('epochs')
assert changes(schema,remove)
required=deepcopy(addition);required['required'].append('optional_note')
assert changes(schema,required)
control=deepcopy(schema);control['definitions']['Epochs']['properties']['policy']['minimum']=0
assert changes(schema,control)
kind=deepcopy(schema);kind['definitions']['SourceKind']['enum'].remove('microphone')
assert changes(schema,kind)
generated=outputs(schema)
for path,content in generated.items():
    assert path.read_text(encoding='utf8')==content
    try:
        path.write_text(content+'\n// manual edit\n',encoding='utf8')
        options=[] if path.name=='events.schema.json' else ['--schema-only']
        result=subprocess.run([sys.executable,str(ROOT/'tools/contracts/generate.py'),'--check',*options],capture_output=True,text=True,encoding='utf8')
        assert result.returncode!=0 and str(path.relative_to(ROOT)).replace('\\','\\\\') in result.stdout,(path,result.stdout,result.stderr)
    finally:
        path.write_text(content,encoding='utf8')
print(json.dumps({'compatibility_mutations':5,'drift_targets':len(generated),'passed':True}))
