"""Transport fault fixture, never an installed model adapter or capability proof."""
import argparse
import json
import os
import sys
import time
parser=argparse.ArgumentParser()
parser.add_argument('--model-identity',required=True)
args,_=parser.parse_known_args()
print(json.dumps({'type':'ready','model_identity':args.model_identity,'isolation':'windows_appcontainer'}),flush=True)
for line in sys.stdin.buffer:
    request=json.loads(line);mode=request['input']['texts'][0]
    if mode=='hang':time.sleep(120)
    if mode=='crash':os._exit(76)
    if mode=='malformed':print('{broken json',flush=True);continue
    if mode=='schema':print(json.dumps({'type':'result','schema_valid':True,'semantic_adoption':'unreviewed','result':{}}),flush=True);continue
    result={key:request[key] for key in ('request_id','model_identity','input_revision','epochs','use_scope')}
    if mode=='old_epoch':result['epochs']['policy']+=1
    if mode=='old_revision':result['input_revision']['number']+=1
    vector=[1.0]+[0.0]*511
    if mode=='dimension':vector.pop()
    result.update(output={'kind':'embedding','vectors':[vector],'dimension':512,'token_counts':[3]},processing_ms=1,warnings=[])
    print(json.dumps({'type':'result','schema_valid':True,'semantic_adoption':'unreviewed','result':result}),flush=True)
