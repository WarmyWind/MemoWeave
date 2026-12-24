"""Regenerate owner exports affected by the additive, separately authorized loopback source kind."""
from pathlib import Path
import json,subprocess,sys
ROOT=Path(__file__).resolve().parents[2];sys.path.insert(0,str(ROOT/'tools/build'))
from run import environment
targets=[('policy','export-policy-schema',[], 'policy/policy.schema.json'),
         ('ingestion','ingestion-schema',[],'ingestion/source.schema.json'),
         ('execution','execution-schema',[],'execution/backend.schema.json'),
         ('understanding','understanding-schema',['context'],'understanding/context.schema.json'),
         ('sync','sync-schema',[],'sync/messages.schema.json')]
env=environment()
for package,binary,args,target in targets:
    p=subprocess.run(['cargo','run','--quiet','-p','memoweave-'+package,'--bin',binary,'--',*args],cwd=ROOT,env=env,capture_output=True)
    if p.returncode:
        (ROOT/'.local/schema-refresh-error.log').write_bytes(p.stderr);raise RuntimeError(binary)
    schema=json.loads(p.stdout);(ROOT/'specs'/target).write_text(json.dumps(schema,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
subprocess.run([sys.executable,str(ROOT/'tools/contracts/generate.py')],cwd=ROOT,check=True)
print(json.dumps({'owner_schema_exports':len(targets),'common_generated':4}))
