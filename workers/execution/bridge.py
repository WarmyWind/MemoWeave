"""Single-run JSONL bridge. Core owns egress authorization and the cancel port.

Only fixed packaged output schema is accepted. Inputs/results stay on pipes,
temporary cwd contains no source files or credentials, stderr is never persisted.
"""
import hmac
import http.server
import json
import os
from pathlib import Path
import queue
import secrets
import shutil
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from agy_acp import BACKEND_ID as AGY_BACKEND_ID, bound_agy_executable, open_agy_acp
from codex_appserver import BACKEND_ID as CODEX_BACKEND_ID, BASE_INSTRUCTIONS_CONTROLLED_READ_ONLY, BASE_INSTRUCTIONS_WORK, ProtocolFailure, executable_metadata, open_appserver, bound_executable, sanitize_error_detail
from hermes_cli import BACKEND_ID as HERMES_BACKEND_ID, bound_hermes_executable, open_hermes
from pi_rpc import BACKEND_ID as PI_BACKEND_ID, bound_pi_executable, open_pi_rpc

ROOT=Path(__file__).resolve().parents[2]
MODEL_OUTPUT_FORMAT = '''Output exactly one JSON object. ReportAST is our application format, not a plain string.
For an answer use this shape, replacing placeholder text with the actual answer to the supplied question:
{"status":"draft","draft":{"schema_version":1,"title":"short heading","blocks":[{"kind":"paragraph","text":"actual answer","sources":[]}],"source_index":[]},"question":null}
Every answer needs nonempty body text; never just copy the question into the title. Cite relevant supplied source frame labels in sources and list each used label as {"id":"that label","label":"readable name"} in source_index. Never invent or append source identifiers.
Other supported body blocks: {"kind":"heading","level":2,"text":"heading"}; {"kind":"list","items":["item"],"sources":[]}; {"kind":"table","headers":["column"],"rows":[["cell"]],"sources":[]}.
If one necessary fact is missing, use {"status":"clarification","draft":null,"question":"one concise question"}. Do not mix draft status with a non-null question. The following request and source data determine the actual content, not these format placeholders.
'''

_DESC_KEYS=('backend_id','harness_version','protocol_sha256','model_provider','model','data_route','capabilities')
DEFAULT_WARM_IDLE_TTL=180.0


_RELAY_OPENER=urllib.request.build_opener(urllib.request.ProxyHandler({}))
_RELAY_MAX_REQ_BYTES=65536
_RELAY_MAX_RESP_BYTES=524288
_RELAY_TIMEOUT_SECS=25.0


def _extract_relay_token(headers):
    auth=headers.get('Authorization') or ''
    if auth:
        low=auth.strip()
        if low[:7].lower()=='bearer ':
            return low[7:].strip()
    tok=headers.get('X-MemoWeave-Token') or ''
    return tok.strip()


class _RetrievalBridgeRelay:
    """Loopback relay so a warm Pi process gets fresh per-turn retrieval tokens and zero idle access."""
    def __init__(self):
        self._token=secrets.token_hex(32)
        self._lock=threading.Lock()
        self._upstream=None
        relay=self
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self,*_args):pass
            def _authenticate_and_upstream(self):
                got=_extract_relay_token(self.headers)
                if not got or not hmac.compare_digest(got,relay._token):
                    self._reply(401,b'{"error":"unauthorized"}');return None
                with relay._lock:up=dict(relay._upstream) if relay._upstream else None
                if not up:
                    self._reply(503,b'{"error":"bridge_inactive"}');return None
                return up
            def _forward(self,method,body=None):
                up=self._authenticate_and_upstream()
                if up is None:return
                clean_path=(self.path or '').split('?',1)[0]
                if not clean_path.startswith('/v1/'):
                    self._reply(404,b'{"error":"not_found"}');return
                headers={
                    'Authorization':f'Bearer {up["token"]}',
                    'X-MemoWeave-Token':up['token'],
                }
                if method=='POST':
                    headers['Content-Type']='application/json'
                req=urllib.request.Request(up['url'].rstrip('/')+clean_path,data=body,method=method,headers=headers)
                try:
                    with _RELAY_OPENER.open(req,timeout=_RELAY_TIMEOUT_SECS) as resp:
                        self._reply(resp.status,resp.read(_RELAY_MAX_RESP_BYTES))
                except urllib.error.HTTPError as he:
                    self._reply(he.code,he.read(_RELAY_MAX_RESP_BYTES))
                except Exception:
                    self._reply(502,b'{"error":"bridge_unreachable"}')
            def do_GET(self):
                self._forward('GET',None)
            def do_POST(self):
                try:
                    raw_len=int(self.headers.get('Content-Length') or '0')
                except ValueError:
                    self._reply(400,b'{"error":"invalid_content_length"}');return
                if raw_len<0 or raw_len>_RELAY_MAX_REQ_BYTES:
                    self._reply(413,b'{"error":"payload_too_large"}');return
                body=self.rfile.read(raw_len) if raw_len>0 else b'{}'
                self._forward('POST',body)
            def _reply(self,code,data):
                self.send_response(code);self.send_header('Content-Type','application/json; charset=utf-8')
                self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)
        self._srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
        self._srv.daemon_threads=True
        self._port=self._srv.server_address[1]
        threading.Thread(target=self._srv.serve_forever,daemon=True).start()
    def spec(self):return {'url':f'http://127.0.0.1:{self._port}','token':self._token}
    def set_upstream(self,spec):
        with self._lock:
            self._upstream={'url':str(spec['url']),'token':str(spec['token'])} if spec else None
    def close(self):
        self.set_upstream(None)
        try:self._srv.shutdown();self._srv.server_close()
        except OSError:pass


class _WarmPool:
    """Bounded warm slot (max 1 active config key, auto-evicted on TTL/mismatch/error/shutdown)."""
    def __init__(self,idle_ttl=DEFAULT_WARM_IDLE_TTL):
        self.idle_ttl=max(0.05,float(idle_ttl));self.slot=None
    @staticmethod
    def make_key(backend_id,exe_sha,provider,model,reasoning,workspace_dir,allow_tools,execution_mode,retrieval_enabled):
        return (str(backend_id or ''),str(exe_sha or ''),str(provider or ''),str(model or ''),
                str(reasoning or ''),str(workspace_dir or ''),bool(allow_tools),str(execution_mode or ''),bool(retrieval_enabled))
    def acquire(self,key):
        s=self.slot
        if not s:return None
        alive=(not s['server'].closed and s['server'].process is not None and s['server'].process.poll() is None)
        if not alive or (time.monotonic()-s['last_used'])>=self.idle_ttl or s['key']!=key:
            self.evict();return None
        self.slot=None;return s
    def store(self,key,server,descriptor,*,relay=None,temp_dir=None):
        self.evict()
        self.slot={'key':key,'server':server,'descriptor':descriptor,'relay':relay,'temp_dir':temp_dir,'last_used':time.monotonic()}
    def evict(self):
        s=self.slot;self.slot=None
        if not s:return
        try:s['server'].close()
        except BaseException:pass
        if s.get('relay'):s['relay'].close()
        if s.get('temp_dir'):shutil.rmtree(s['temp_dir'],ignore_errors=True)
_PRE_OUTPUT_RETRY_CODES=frozenset({'timeout','turn_timeout','rpc_timeout','process_exited','get_state_timeout','get_available_models_timeout','set_model_timeout','set_thinking_level_timeout','connection_closed','rate_limited','turn_failed'})
_PRE_OUTPUT_NO_RETRY_HINTS=('budget','quota exhausted','billing','payment','insufficient_quota','invalid api key','permission_denied','forbidden','403','401','400','invalid_argument','context length','invalid_workspace','cancelled')
def _is_retryable_pre_output_failure(err):
    if not isinstance(err,ProtocolFailure):return False
    code=str(err.code or '')
    if code not in _PRE_OUTPUT_RETRY_CODES and not code.endswith('_timeout'):return False
    low=(err.detail or '').lower()
    if any(h in low for h in _PRE_OUTPUT_NO_RETRY_HINTS):return False
    return True
_is_retryable_pi_failure=_is_retryable_pre_output_failure
def _validate_retrieval_bridge(raw):
    if raw is None:return None
    if not isinstance(raw,dict) or set(raw)!={'url','token'}:raise ProtocolFailure('invalid_input')
    url=raw.get('url');tok=raw.get('token')
    if not isinstance(url,str) or not isinstance(tok,str) or not url.startswith('http://127.0.0.1:') or len(url)>128:raise ProtocolFailure('invalid_input')
    if len(tok)!=64 or not all(c in '0123456789abcdefABCDEF' for c in tok):raise ProtocolFailure('invalid_input')
    return {'url':url,'token':tok}
def _wire_descriptor(desc):
    return {k:desc[k] for k in _DESC_KEYS if k in desc}
_emit_lock=threading.Lock()
def formatted_prompt(text):
    return MODEL_OUTPUT_FORMAT+'\n'+text
def emit(value):
    with _emit_lock:
        print(json.dumps(value,ensure_ascii=False),flush=True)
def output_schema(allowed_source_ids=None):
    ast=json.loads((ROOT/'specs/reporting/report-ast.schema.json').read_text(encoding='utf8'))
    definitions=ast.pop('definitions',{})
    if allowed_source_ids is not None:
        if not isinstance(allowed_source_ids,list) or not 1<=len(allowed_source_ids)<=64 or not all(isinstance(s,str) and 0<len(s)<=128 and all(c.isascii() and (c.isalnum() or c in '-_.') for c in s) for s in allowed_source_ids) or len(set(allowed_source_ids))!=len(allowed_source_ids):raise ProtocolFailure('invalid_source_catalog')
        definitions['SourceLabel']['properties']['id']['enum']=allowed_source_ids
        def restrict(value):
            if isinstance(value,dict):
                for key,child in value.items():
                    if key=='sources' and isinstance(child,dict) and child.get('type')=='array':child['items']={'type':'string','enum':allowed_source_ids}
                    else:restrict(child)
            elif isinstance(value,list):
                for child in value:restrict(child)
        restrict(definitions)
    definitions['MemoWeaveReportAst']=ast
    # A model-generated answer/draft must contain body content, not just echo Q1
    # in a title. The host still validates the returned AST independently.
    ast['properties']['blocks']['minItems']=1
    schema={'type':'object','properties':{'status':{'type':'string','enum':['draft','clarification']},
        'draft':{'anyOf':[{'$ref':'#/definitions/MemoWeaveReportAst'},{'type':'null'}]},
        'question':{'type':['string','null']}},'required':['status','draft','question'],'additionalProperties':False,'definitions':definitions}
    def adapt(value):
        if isinstance(value,dict):
            # The tagged variants have disjoint literal kind values, so their
            # oneOf -> anyOf adaptation preserves this AST's accepted language.
            if 'oneOf' in value:
                tags=[]
                for variant in value['oneOf']:
                    values=variant.get('properties',{}).get('kind',{}).get('enum',[])
                    if len(values)!=1 or 'kind' not in variant.get('required',[]):raise ProtocolFailure('unsupported_ast_union')
                    tags.append(values[0])
                if len(tags)!=len(set(tags)):raise ProtocolFailure('overlapping_ast_union')
                value['anyOf']=value.pop('oneOf')
            value.pop('$schema',None)
            for child in value.values():adapt(child)
        elif isinstance(value,list):
            for child in value:adapt(child)
    adapt(schema)
    return schema

def _stdin_lines():
    fd=sys.stdin.fileno()
    buf=bytearray()
    while True:
        try:chunk=os.read(fd,4096)
        except OSError:break
        if not chunk:
            if buf:yield bytes(buf)
            break
        buf.extend(chunk)
        while True:
            nl=buf.find(b'\n')
            if nl<0:
                if len(buf)>512<<10:
                    yield bytes(buf)
                    return
                break
            line_bytes=bytes(buf[:nl+1])
            del buf[:nl+1]
            yield line_bytes

def _sanitize_report_text(val,*,single_line=False,max_chars=60000):
    raw=json.dumps(val,ensure_ascii=False) if isinstance(val,(dict,list)) else str(val)
    cleaned=''.join(
        ch for ch in raw
        if not ((ord(ch)<0x20 and ch not in ('\n','\r','\t')) or ch in ('\ufffe','\uffff'))
    )
    if single_line:
        cleaned=' '.join(cleaned.replace('\r',' ').replace('\n',' ').split())
    return cleaned[:max_chars]


def _normalize_readonly_output(output,request,is_codex):
    """Tolerates direct inner JSON or dict-typed block text on strict readonly JSON weave/grooming calls
    for non-Codex harnesses (Pi CLI / AGY / Hermes) while leaving Chat Q&A and Codex 100% untouched."""
    if not isinstance(output,dict):
        return output
    is_strict_readonly_json=(not is_codex
        and request.get('allowed_source_ids')==['Q1']
        and '严格只读 JSON 模式' in str(request.get('text') or ''))
    if not is_strict_readonly_json:
        return output
    if set(output)=={'status','draft','question'}:
        if output.get('status')=='draft' and isinstance(output.get('draft'),dict):
            raw_draft=output['draft']
            title=_sanitize_report_text(raw_draft.get('title') or '',single_line=True,max_chars=256).strip() or '结构化结果'
            norm_blocks=[]
            blocks=raw_draft.get('blocks')
            if isinstance(blocks,list):
                for blk in blocks:
                    if not isinstance(blk,dict):
                        continue
                    kind=blk.get('kind')
                    if kind=='paragraph':
                        txt=_sanitize_report_text(blk.get('text','')).strip()
                        if txt:
                            norm_blocks.append({'kind':'paragraph','text':txt,'sources':[]})
                    elif kind=='heading':
                        txt=_sanitize_report_text(blk.get('text',''),single_line=True,max_chars=512).strip()
                        lvl=blk.get('level') if blk.get('level') in (1,2,3) else 2
                        if txt:
                            norm_blocks.append({'kind':'heading','level':lvl,'text':txt})
                    elif kind=='list' and isinstance(blk.get('items'),list):
                        items=[_sanitize_report_text(it).strip() for it in blk['items']]
                        items=[it for it in items if it]
                        if items:
                            norm_blocks.append({'kind':'list','items':items,'sources':[]})
            if not norm_blocks:
                fallback_txt=_sanitize_report_text(raw_draft).strip()
                if fallback_txt:
                    norm_blocks=[{'kind':'paragraph','text':fallback_txt,'sources':[]}]
            if norm_blocks:
                return {
                    'status':'draft',
                    'draft':{
                        'schema_version':1,
                        'title':title,
                        'blocks':norm_blocks,
                        'source_index':[],
                    },
                    'question':None,
                }
        return output
    if output:
        return {
            'status':'draft',
            'draft':{
                'schema_version':1,
                'title':'结构化结果',
                'blocks':[{'kind':'paragraph','text':_sanitize_report_text(output),'sources':[]}],
                'source_index':[],
            },
            'question':None,
        }
    return output


def execute_request(line,inbox,*,warm_pool=None,persistent=False):
    server=None;work_mode=False;stream_work_answer=False;descriptor=None;warm_reused=False;warm_key=None
    active_relay=None;active_temp_dir=None;turn_done=threading.Event();ctrl_thread=None
    state={'ready':False,'boundary':False,'started':False,'delta':False,'tool':False,'turn_sent':False}
    result={'status':'unknown','output':None,'markdown':None,'tool_steps':[],'stop_acknowledged':False,'usage':None,'code':'bridge_unavailable','warm_reused':False}
    try:
        if len(line)>512<<10 or not line.endswith(b'\n'):raise ProtocolFailure('invalid_input_size')
        request=json.loads(line)
        opt_keys={'executable','allowed_source_ids','execution_mode','workspace_dir','backend_id','provider','model','thinking','reasoning','expected_harness_version','retrieval_bridge'}
        req_keys={'schema_version','text','expected_model','expected_provider','expected_protocol_sha256','expected_configuration_sha256'}
        if not isinstance(request,dict) or set(request)-opt_keys!=req_keys or request['schema_version']!=1 or not isinstance(request['text'],str) or not request['text']:
            raise ProtocolFailure('invalid_input')
        for opt_k in ('provider','model','thinking','reasoning','expected_harness_version'):
            v=request.get(opt_k)
            if v is not None and not isinstance(v,str):raise ProtocolFailure('invalid_input')
        req_provider=(request.get('provider') or '').strip() or None
        req_model=(request.get('model') or '').strip() or None
        req_thinking=(request.get('thinking') or '').strip() or None
        req_reasoning=(request.get('reasoning') or '').strip() or None
        req_harness_ver=(request.get('expected_harness_version') or '').strip() or None
        req_bridge=_validate_retrieval_bridge(request.get('retrieval_bridge'))
        backend_id=request.get('backend_id',CODEX_BACKEND_ID)
        if backend_id not in (CODEX_BACKEND_ID,AGY_BACKEND_ID,PI_BACKEND_ID,HERMES_BACKEND_ID):
            raise ProtocolFailure('unsupported_backend')
        is_agy=(backend_id==AGY_BACKEND_ID)
        is_pi=(backend_id==PI_BACKEND_ID)
        is_hermes=(backend_id==HERMES_BACKEND_ID)
        is_codex=(backend_id==CODEX_BACKEND_ID)
        eff_effort=(req_thinking or req_reasoning or '').lower()
        ph_timeout=320 if eff_effort in ('xhigh','max','ultra') else 300
        execution_mode=request.get('execution_mode','read_only')
        if execution_mode not in ('read_only','request_approval','full_access'):
            raise ProtocolFailure('invalid_execution_mode')
        work_mode=execution_mode in ('request_approval','full_access')
        controlled_ro_bridge=(execution_mode=='read_only' and req_bridge is not None)
        stream_work_answer=work_mode or controlled_ro_bridge
        schema=None if stream_work_answer else output_schema(request.get('allowed_source_ids'))
        cancelled=threading.Event()
        approval_lock=threading.Condition()
        approvals={}
        def control():
            while not turn_done.is_set():
                try:raw=inbox.get(timeout=0.05)
                except queue.Empty:continue
                if raw is None or len(raw)>4096:cancelled.set();break
                try:value=json.loads(raw)
                except ValueError:cancelled.set();break
                if value=={'cancel':True} or value=={'shutdown':True}:cancelled.set();break
                if isinstance(value,dict) and isinstance(value.get('approval_response'),dict):
                    resp=value['approval_response']
                    req_id=str(resp.get('request_id') or '')
                    if req_id:
                        with approval_lock:
                            approvals[req_id]=bool(resp.get('approve'))
                            approval_lock.notify_all()
                        continue
                cancelled.set();break
            if not turn_done.is_set():cancelled.set()
            with approval_lock:approval_lock.notify_all()
        ctrl_thread=threading.Thread(target=control,daemon=True)
        ctrl_thread.start()
        bind_fn={CODEX_BACKEND_ID:bound_executable,AGY_BACKEND_ID:bound_agy_executable,PI_BACKEND_ID:bound_pi_executable,HERMES_BACKEND_ID:bound_hermes_executable}[backend_id]
        binding=bind_fn(request.get('executable'));executable=binding['executable']
        metadata=executable_metadata(executable) if is_codex else None
        if metadata and metadata['protocol_sha256']!=request['expected_protocol_sha256']:raise ProtocolFailure('incompatible_protocol_digest')

        def on_activity(step):
            state['tool']=True;emit({'event':'activity','step':step})
        def on_delta(text):
            if text:state['delta']=True;emit({'event':'delta','text':text})
        def on_thinking(delta):
            if delta:emit({'event':'thinking','delta':delta})
        def emit_once(flag,payload):
            if not state[flag]:
                state[flag]=True;emit(payload)
        def on_approval(req_id,method,summary,details):
            emit({'event':'approval_needed','request_id':req_id,'method':method,'summary':summary,'details':details})
            with approval_lock:
                while req_id not in approvals and not cancelled.is_set():
                    approval_lock.wait(timeout=0.2)
                if cancelled.is_set():return False
                return bool(approvals.pop(req_id,False))

        def verify_desc(srv,desc,allow_tools,has_bridge=False):
            if desc.get('protocol_sha256')!=request['expected_protocol_sha256']:raise ProtocolFailure('incompatible_protocol_digest')
            if desc['model']!=request['expected_model'] or desc['model_provider']!=request['expected_provider']:raise ProtocolFailure('backend_changed')
            if not allow_tools and not has_bridge and srv.configuration_sha256!=request['expected_configuration_sha256']:raise ProtocolFailure('backend_configuration_changed')
            bind_fn(binding)

        def open_and_start(work_path,allow_tools,mode_arg,use_warm=True):
            nonlocal warm_reused,warm_key,active_relay,active_temp_dir
            rb=req_bridge
            has_bridge=bool(rb)
            act_cb=on_activity if (allow_tools or has_bridge) else None
            delta_cb=on_delta if (allow_tools or has_bridge) else None
            appr_cb=on_approval if allow_tools else None
            if is_pi and warm_pool is not None:
                warm_key=_WarmPool.make_key(backend_id,binding['executable_sha256'],
                    req_provider or request['expected_provider'],req_model or request['expected_model'],
                    eff_effort,work_path if (allow_tools or has_bridge) else '',allow_tools,mode_arg,has_bridge)
                if use_warm:
                    slot=warm_pool.acquire(warm_key)
                    if slot is not None:
                        srv=slot['server'];desc=slot['descriptor'];relay=slot.get('relay');tdir=slot.get('temp_dir')
                        try:
                            srv.rebind_callbacks(live=lambda:not cancelled.is_set(),on_activity=act_cb,on_approval=appr_cb,on_delta=delta_cb,on_thinking=on_thinking)
                            verify_desc(srv,desc,allow_tools,has_bridge=has_bridge)
                            if relay:relay.set_upstream(rb)
                            srv.reset_ephemeral_session()
                            if active_temp_dir and active_temp_dir!=tdir:
                                shutil.rmtree(active_temp_dir,ignore_errors=True)
                            warm_reused=True;active_relay=relay;active_temp_dir=tdir
                            return srv,desc
                        except BaseException:
                            try:srv.close()
                            except BaseException:pass
                            if relay:relay.close()
                            if tdir:shutil.rmtree(tdir,ignore_errors=True)
                            warm_reused=False
                else:
                    warm_pool.evict()
            elif warm_pool is not None:
                warm_pool.evict()
            if is_agy:
                srv=None;desc=None;last_err=None
                for attempt in range(2):
                    if attempt>0:
                        if cancelled.is_set():raise ProtocolFailure('cancelled_before_model_send')
                        time.sleep(0.35)
                    candidate=None
                    try:
                        candidate=open_agy_acp(executable,work_path,live=lambda:not cancelled.is_set(),allow_tools=allow_tools,execution_mode=mode_arg,on_activity=act_cb,on_approval=appr_cb,on_delta=delta_cb,on_thinking=on_thinking,retrieval_bridge=rb)
                        desc=candidate.start_thread(work_path,mode=mode_arg)
                        srv=candidate;last_err=None;break
                    except ProtocolFailure as err:
                        if candidate:candidate.close()
                        last_err=err
                        if err.code not in ('missing_authentication','connection_closed') or cancelled.is_set():
                            raise
                if last_err is not None:raise last_err
            elif is_pi:
                eff_thinking=req_thinking if req_thinking is not None else req_reasoning
                pi_rb=rb
                if warm_pool is not None and rb is not None:
                    active_relay=_RetrievalBridgeRelay();active_relay.set_upstream(rb);pi_rb=active_relay.spec()
                srv=open_pi_rpc(executable,work_path,live=lambda:not cancelled.is_set(),allow_tools=allow_tools,execution_mode=mode_arg,provider=req_provider,model=req_model,thinking=eff_thinking,on_activity=act_cb,on_approval=appr_cb,on_delta=delta_cb,on_thinking=on_thinking,retrieval_bridge=pi_rb)
                try:
                    desc=srv.start_thread(work_path,mode=mode_arg,provider=req_provider,model=req_model,thinking=eff_thinking)
                except BaseException:
                    srv.close();raise
            elif is_hermes:
                eff_reasoning=req_reasoning if req_reasoning is not None else req_thinking
                hermes_fast=bool(req_provider and req_model)
                srv=open_hermes(executable,work_path,live=lambda:not cancelled.is_set(),allow_tools=allow_tools,execution_mode=mode_arg,provider=req_provider,model=req_model,reasoning=eff_reasoning,on_activity=act_cb,on_approval=appr_cb,on_delta=delta_cb,on_thinking=on_thinking,version=req_harness_ver if hermes_fast else None,fast_turn=hermes_fast,retrieval_bridge=rb)
                try:
                    desc=srv.start_thread(work_path,mode=mode_arg,provider=req_provider,model=req_model,reasoning=eff_reasoning)
                except BaseException:
                    srv.close();raise
            else:
                srv=open_appserver(executable,work_path,live=lambda:not cancelled.is_set(),allow_tools=allow_tools,on_activity=act_cb,on_approval=appr_cb,on_delta=delta_cb,on_thinking=on_thinking,retrieval_bridge=rb)
                try:
                    desc=srv.start_thread(work_path,mode=mode_arg);desc.update(metadata)
                except BaseException:
                    srv.close();raise
            try:verify_desc(srv,desc,allow_tools,has_bridge=has_bridge)
            except BaseException:
                srv.close();raise
            return srv,desc

        def run_attempt(fn):
            nonlocal server,warm_reused,active_relay
            for attempt in range(2):
                try:
                    return fn(attempt==0)
                except ProtocolFailure as err:
                    had_native=bool(server and getattr(server,'native_items',0)>0)
                    can_retry=(attempt==0 and not cancelled.is_set()
                        and not state['delta'] and not state['tool'] and not had_native
                        and _is_retryable_pre_output_failure(err))
                    if not can_retry:
                        raise
                    if server:
                        try:server.close()
                        finally:server=None
                    if active_relay:
                        active_relay.close();active_relay=None
                    warm_reused=False
                    if cancelled.wait(0.8):
                        raise ProtocolFailure('cancelled_ack_interrupted' if state['started'] else 'cancelled_before_model_send')

        if stream_work_answer:
            ws_raw=request.get('workspace_dir')
            if work_mode:
                if not isinstance(ws_raw,str) or not ws_raw or not Path(ws_raw).is_dir():raise ProtocolFailure('invalid_workspace')
                work_path=str(Path(ws_raw).resolve(strict=True))
            elif isinstance(ws_raw,str) and ws_raw and Path(ws_raw).is_dir():
                work_path=str(Path(ws_raw).resolve(strict=True))
            else:
                prefix={AGY_BACKEND_ID:'MemoWeave-agy-run-',PI_BACKEND_ID:'MemoWeave-pi-run-',HERMES_BACKEND_ID:'MemoWeave-hermes-run-',CODEX_BACKEND_ID:'MemoWeave-codex-run-'}[backend_id]
                active_temp_dir=tempfile.mkdtemp(prefix=prefix)
                work_path=active_temp_dir
            base_prompt=BASE_INSTRUCTIONS_WORK if work_mode else BASE_INSTRUCTIONS_CONTROLLED_READ_ONLY
            def do_work(use_warm):
                nonlocal server,descriptor
                server,descriptor=open_and_start(work_path,bool(work_mode),execution_mode,use_warm=use_warm)
                emit_once('ready',{'event':'ready','descriptor':_wire_descriptor(descriptor)})
                if cancelled.is_set():raise ProtocolFailure('cancelled_before_model_send')
                emit_once('boundary',{'event':'send_boundary'})
                turn_text=(base_prompt+'\n\n'+request['text']) if not is_codex else request['text']
                state['turn_sent']=True
                server.start_turn(turn_text,None);emit_once('started',{'event':'started'})
                return server.wait_turn(timeout=ph_timeout if (is_pi or is_hermes) else 240,expect_json=False)
            markdown=run_attempt(do_work)
            if cancelled.is_set():
                result.update(status='stopped',stop_acknowledged=True,code='completed_before_cancel')
            else:
                result.update(status='work_answer',markdown=markdown,tool_steps=server.tool_steps,code=None)
        else:
            prefix={AGY_BACKEND_ID:'MemoWeave-agy-run-',PI_BACKEND_ID:'MemoWeave-pi-run-',HERMES_BACKEND_ID:'MemoWeave-hermes-run-',CODEX_BACKEND_ID:'MemoWeave-codex-run-'}[backend_id]
            active_temp_dir=tempfile.mkdtemp(prefix=prefix)
            def do_readonly(use_warm):
                nonlocal server,descriptor
                server,descriptor=open_and_start(active_temp_dir,False,'read_only',use_warm=use_warm)
                emit_once('ready',{'event':'ready','descriptor':_wire_descriptor(descriptor)})
                if cancelled.is_set():raise ProtocolFailure('cancelled_before_model_send')
                emit_once('boundary',{'event':'send_boundary'})
                state['turn_sent']=True
                if not is_codex:
                    ro_prompt=('CRITICAL: You are running in read-only JSON mode. Do NOT invoke any tools, commands, or file operations. Reply ONLY with one valid JSON object matching the format below.\n'
                        +formatted_prompt(request['text']))
                    server.start_turn(ro_prompt,None);emit_once('started',{'event':'started'})
                    return server.wait_turn(timeout=ph_timeout if (is_pi or is_hermes) else 180,expect_json=True)
                server.start_turn(formatted_prompt(request['text']),schema);emit_once('started',{'event':'started'})
                return server.wait_turn()
            output=run_attempt(do_readonly)
            if cancelled.is_set():
                result.update(status='stopped',stop_acknowledged=True,code='completed_before_cancel')
            else:
                output=_normalize_readonly_output(output,request,is_codex)
                if not isinstance(output,dict) or set(output)!={'status','draft','question'}:raise ProtocolFailure('invalid_output')
                elif output['status']=='clarification' and output['draft'] is None and isinstance(output['question'],str) and 0<len(output['question'])<=2048:
                    result.update(status='clarification',output=output,code=None)
                elif output['status']=='draft' and isinstance(output['draft'],dict) and output['question'] is None:
                    result.update(status='draft',output=output,code=None)
                else:raise ProtocolFailure('invalid_output')
    except ProtocolFailure as error:
        result['code']=error.code
        if getattr(error,'detail',None):result['detail']=error.detail
        if error.code.startswith('cancelled_ack_'):result.update(status='stopped',stop_acknowledged=True)
        elif not state.get('turn_sent') and (not server or not server.turn_sent):result['status']='not_sent'
    except (OSError,ValueError,KeyError,TypeError) as exc:
        result['code']='bridge_transport_failed'
        det=sanitize_error_detail(f'{type(exc).__name__}: {exc}')
        if det:result['detail']=det
    finally:
        result['warm_reused']=bool(warm_reused)
        if server:
            result['usage']=server.usage;result['native_items']=server.native_items
            if stream_work_answer:result['tool_steps']=server.tool_steps
        if active_relay:
            active_relay.set_upstream(None)
        keep_warm=(persistent and warm_pool is not None and warm_key is not None and server is not None
            and result.get('status') in ('work_answer','draft','clarification')
            and result.get('code') is None and not getattr(server,'closed',True)
            and server.process is not None and server.process.poll() is None)
        if keep_warm:
            server.rebind_callbacks(live=lambda:True,on_activity=None,on_approval=None,on_delta=None,on_thinking=None)
            warm_pool.store(warm_key,server,descriptor,relay=active_relay,temp_dir=active_temp_dir)
        else:
            if server:
                try:server.close()
                except BaseException:pass
            if active_relay:active_relay.close()
            if active_temp_dir:shutil.rmtree(active_temp_dir,ignore_errors=True)
            if warm_pool is not None:warm_pool.evict()
        turn_done.set()
        if persistent and ctrl_thread is not None and ctrl_thread.is_alive():
            try:ctrl_thread.join(timeout=0.5)
            except RuntimeError:pass
        emit({'event':'result','result':result})


def _start_stdin_inbox():
    inbox=queue.Queue()
    def pump():
        try:
            for raw in _stdin_lines():inbox.put(raw)
        finally:
            inbox.put(None)
    threading.Thread(target=pump,daemon=True).start()
    return inbox


def main(argv=None):
    args=list(sys.argv[1:] if argv is None else argv)
    persistent='--persistent' in args
    idle_ttl=DEFAULT_WARM_IDLE_TTL
    if '--idle-ttl' in args:
        idx=args.index('--idle-ttl')
        if idx+1<len(args):
            try:idle_ttl=max(0.05,min(600.0,float(args[idx+1])))
            except ValueError:idle_ttl=DEFAULT_WARM_IDLE_TTL
    inbox=_start_stdin_inbox()
    if not persistent:
        first=inbox.get()
        execute_request(first or b'',inbox,warm_pool=None,persistent=False)
        return
    pool=_WarmPool(idle_ttl=idle_ttl)
    try:
        while True:
            try:line=inbox.get(timeout=pool.idle_ttl)
            except queue.Empty:
                pool.evict();break
            if line is None:
                pool.evict();break
            try:
                peek=json.loads(line)
                if peek=={'shutdown':True}:
                    pool.evict();break
            except ValueError:
                pass
            execute_request(line,inbox,warm_pool=pool,persistent=True)
    finally:
        pool.evict()

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8');main()
