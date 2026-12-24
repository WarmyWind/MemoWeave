"""Authored JSONL fault source; never launches Codex or accesses a network."""
import json
import sys
import time
r=json.loads(sys.stdin.buffer.readline());mode=r['text']
def send(v):print(json.dumps(v),flush=True)
def result(status,ack=False,output=None):send({'event':'result','result':{'status':status,'stop_acknowledged':ack,'output':output,'usage':None,'code':None,'native_items':0}})
if mode=='bad_json':print('not-json',flush=True);raise SystemExit()
if mode=='oversize':print('x'*(2<<20),flush=True);raise SystemExit()
if mode=='ack_without_start':result('stopped',True);raise SystemExit()
send({'event':'ready','descriptor':{'backend_id':'installed-codex-app-server-v1','harness_version':'0.167.0',
    'protocol_sha256':r['expected_protocol_sha256'],'model_provider':r['expected_provider'],'model':r['expected_model'],
    'data_route':{'kind':'external','provider_id':r['expected_provider']},'capabilities':{'structured_drafts':True,
    'ephemeral_threads':True,'interruption':True,'native_tools':False,'original_file_edits':False,'external_delivery':False,'provider_hard_output_token_limit':False}}})
send({'event':'send_boundary'});send({'event':'started'})
if mode in ['cancel_ack','cancel_no_ack']:
    json.loads(sys.stdin.buffer.readline())
    if mode=='cancel_ack':result('stopped',True)
    else:time.sleep(10)
else:
    source='OTHER' if mode=='unapproved_source' else 'S1'
    result('draft',output={'status':'draft','question':None,'draft':{'schema_version':1,'title':'Authored fixture',
        'blocks':[] if mode=='empty_report' else [{'kind':'paragraph','text':'模拟草稿，尚未完成。','sources':[source]}],'source_index':[{'id':source,'label':'fixture only'}]}})
