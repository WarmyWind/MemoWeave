"""Trusted byte relay; owns no application profile, store connection or secret.

It starts the fixed worker in AppContainer and transfers bounded JSON lines. It
never interprets source text as a path or operation. Closing this broker's Job
handle (including forced exit) terminates the entire worker process tree.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import sys
import threading
import time

sys.path.insert(0,str(Path(__file__).resolve().parent))
from winbox import SandboxedProcess,NamedInput,profile,free_sid

def emit(value):
    raw=json.dumps(value,ensure_ascii=False,allow_nan=False).encode('utf8')
    if len(raw)>2*1024*1024:raise ValueError('output_limit')
    sys.stdout.buffer.write(raw+b'\n');sys.stdout.buffer.flush()

def native(args):
    sys.path.insert(0,args.site_packages)
    from jsonschema import Draft7Validator
    root=Path(__file__).resolve().parents[3]
    native_root=root/'.tools/llama';model_root=Path(args.model_root)
    executable=native_root/'llama-completion.exe'
    if not executable.is_file():raise ValueError('native_runtime_unavailable')
    schema=json.loads(Path(args.schema).read_text(encoding='utf8'))
    request_validator=Draft7Validator({'$ref':'#/definitions/InferenceRequest','definitions':schema['definitions']})
    result_validator=Draft7Validator({'$ref':'#/definitions/InferenceResult','definitions':schema['definitions']})
    emit({'type':'ready','model_identity':args.model_identity,'isolation':'windows_appcontainer'})
    for raw in iter(lambda:sys.stdin.buffer.readline(8*1024*1024+1),b''):
        if len(raw)>8*1024*1024:raise ValueError('input_limit')
        request_id=None;native_exit=None
        try:
            request=json.loads(raw);request_id=request.get('request_id');request_validator.validate(request)
            if request['capability']!='structured_generation' or request['model_identity']!=args.model_identity or request['input']['kind']!='structured_text':raise ValueError('wrong_model')
            value=request['input'];output_schema=value['output_schema']
            def local(value,depth=0):
                if depth>64:return False
                if isinstance(value,dict):return all((key!='$ref' or isinstance(item,str) and item.startswith('#/')) and local(item,depth+1) for key,item in value.items())
                if isinstance(value,list):return all(local(x,depth+1) for x in value)
                return True
            if len(value['text'].encode('utf8'))>24576 or len(json.dumps(output_schema).encode())>65536 or not local(output_schema):raise ValueError('structured_limit')
            Draft7Validator.check_schema(output_schema)
            text=value['text'].replace('<|','＜|')
            prompt='<|im_start|>system\n你负责将给定材料转成JSON。只提取明确的信息，不编造事实，不把未完成工作当作完成。返回一个JSON对象，不解释。输出Schema：'+json.dumps(output_schema,ensure_ascii=False)+'<|im_end|>\n<|im_start|>user\n'+text+'<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n'
            sid,sid_text=profile();free_sid(sid)
            cpu_only=args.native_device=='cpu'
            start=time.perf_counter();model_warnings=['background_cpu_execution'] if cpu_only else []
            gpu=not cpu_only
            emit({'type':'progress','phase':'cpu_inference' if cpu_only else 'prepare_native_input'})
            inputs=[NamedInput(prompt.encode('utf8'),sid_text),NamedInput(json.dumps(output_schema,ensure_ascii=False).encode('utf8'),sid_text)]
            device=['-ngl','99'] if gpu else ['-ngl','0','--device','none','--no-kv-offload']
            command=[str(executable),'-m',str(model_root/'Qwen3-4B-Q4_K_M.gguf'),*device,'-t','4','-c','16384','-b','512','-ub','128','-n','1024','--seed','13','--temp','0','--no-display-prompt','-no-cnv','--simple-io','--no-context-shift','-f',inputs[0].path,'--json-schema-file',inputs[1].path,'--color','off','--no-warmup']
            process=None;diagnostics=set()
            try:
                process=SandboxedProcess(command,[native_root,model_root],cwd=native_root,memory_mb=args.memory_mb)
                emit({'type':'progress','phase':'native_inference'})
                process.stdin.close();process.stdin=None
                def drain():
                    tail=b''
                    while chunk:=process.stderr.read(4096):
                        window=(tail+chunk).lower()
                        if b'cuda error: out of memory' in window:diagnostics.add('cuda_out_of_memory')
                        tail=window[-128:]
                diagnostic_thread=threading.Thread(target=drain,daemon=True);diagnostic_thread.start()
                out=process.stdout.read(2*1024*1024+1)
                if len(out)>2*1024*1024:raise ValueError('output_limit')
                native_exit=process.wait(120);diagnostic_thread.join(1)
                if native_exit!=0:raise ValueError('cuda_out_of_memory' if 'cuda_out_of_memory' in diagnostics else 'native_inference_failed')
            finally:
                if process:process.kill();process.close()
                for item in inputs:item.close()
            data=None;text=out.decode('utf8')
            # CLI can add a completion suffix. Decode exactly one JSON value and
            # validate it; no model repair/retry and no semantic adoption here.
            for position,char in enumerate(text):
                if char in '{[':
                    try:data,_=json.JSONDecoder().raw_decode(text[position:]);break
                    except ValueError:continue
            if data is None:raise ValueError('invalid_model_json')
            Draft7Validator(output_schema).validate(data)
            result={key:request[key] for key in ('request_id','model_identity','input_revision','epochs','use_scope')}
            result.update(output={'kind':'structured_generation','data':data},processing_ms=round((time.perf_counter()-start)*1000),warnings=['local_generation_semantics_require_business_validation',*model_warnings])
            result_validator.validate(result)
            emit({'type':'result','schema_valid':True,'semantic_adoption':'unreviewed','result':result})
        except Exception as error:
            # Closed diagnostics only; never relay exception text/model output.
            detail=str(error) if isinstance(error,ValueError) and str(error) in {'wrong_model','structured_limit','output_limit','native_inference_failed','invalid_model_json','cuda_out_of_memory'} else None
            emit({'type':'error','request_id':request_id,'code':type(error).__name__,'detail':detail,'native_exit':native_exit})
    return 0

def run(args):
    python=Path(sys.executable).resolve()
    worker=Path(__file__).with_name('worker.py')
    cmd=[str(python),'-I','-B',str(worker),'--site-packages',args.site_packages,'--schema',args.schema,'--capability',args.capability,'--model-root',args.model_root,'--model-identity',args.model_identity]
    read=[python.parent,Path(args.site_packages),worker.parent,Path(args.schema),Path(args.model_root)]
    process=SandboxedProcess(cmd,read,cwd=worker.parent,memory_mb=args.memory_mb)
    def send():
        try:
            for line in iter(lambda:sys.stdin.buffer.readline(8*1024*1024+1),b''):
                if len(line)>8*1024*1024:raise ValueError('input_limit')
                process.stdin.write(line)
            process.stdin.close()
        except (OSError,ValueError):process.kill()
    def discard_errors():
        # Bound memory and suppress native libraries' source-bearing diagnostics.
        while process.stderr.read(4096):pass
    threading.Thread(target=send,daemon=True).start()
    threading.Thread(target=discard_errors,daemon=True).start()
    try:
        for line in iter(lambda:process.stdout.readline(2*1024*1024+1),b''):
            if len(line)>2*1024*1024:raise ValueError('output_limit')
            sys.stdout.buffer.write(line);sys.stdout.buffer.flush()
        return process.wait()
    finally:process.kill();process.close()

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('site-packages','schema','capability','model-root','model-identity'):parser.add_argument('--'+name,required=True)
    parser.add_argument('--memory-mb',type=int,default=1900)
    parser.add_argument('--native-device',choices=('auto','cpu'),default='auto')
    try:
        args=parser.parse_args()
        raise SystemExit(native(args) if args.capability=='structured_generation' else run(args))
    except Exception as error:
        import json
        print(json.dumps({'type':'fatal','code':type(error).__name__}),flush=True);raise SystemExit(1)
