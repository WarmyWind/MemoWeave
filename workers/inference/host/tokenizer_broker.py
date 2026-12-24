"""Fixed local vocabulary operator. Native text travels over anonymous stdin only."""
from __future__ import annotations
import argparse,hashlib,json,sys,threading,time
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
from winbox import SandboxedProcess
def emit(value):
    raw=json.dumps(value,ensure_ascii=False,allow_nan=False).encode('utf8')
    if len(raw)>65536:raise ValueError('meter_output_limit')
    sys.stdout.buffer.write(raw+b'\n');sys.stdout.buffer.flush()
def serve(args):
    root=Path(__file__).resolve().parents[3];native=root/'.tools/llama';model_root=Path(args.model_root)
    manifest=json.loads((model_root/'manifest.json').read_text(encoding='utf8'))
    files=[entry['path'] for entry in manifest['files'] if entry['path'] in ('Qwen3-4B-Q4_K_M.gguf','Qwen3-4B-vocab.gguf')]
    if len(files)!=1:raise ValueError('meter_vocabulary_manifest')
    model=model_root/files[0]
    emit({'type':'ready','model_identity':args.model_identity,'isolation':'windows_appcontainer'})
    for raw in iter(lambda:sys.stdin.buffer.readline(512*1024+1),b''):
        request_id=None;process=None
        try:
            if len(raw)>512*1024:raise ValueError('meter_input_limit')
            request=json.loads(raw);request_id=request.get('request_id')
            if request['model_identity']!=args.model_identity or request['capability']!='structured_generation' or request['input']['kind']!='structured_text':raise ValueError('meter_contract')
            text=request['input']['text'];data=text.encode('utf8')
            if len(data)>128*1024:raise ValueError('meter_text_limit')
            command=[str(native/'llama-tokenize.exe'),'-m',str(model),'--stdin','--ids','--no-bos','--no-parse-special','--no-escape','--offline','-t','4','-c','512','-ngl','0']
            start=time.perf_counter();process=SandboxedProcess(command,[native,model_root],cwd=native,memory_mb=args.memory_mb,package_namespace='Models')
            def drain():
                while process.stderr.read(4096):pass
            threading.Thread(target=drain,daemon=True).start()
            # Consume before writing a potentially large input to prevent pipe deadlock.
            def send():
                try:process.stdin.write(data);process.stdin.close();process.stdin=None
                except (OSError,ValueError):process.kill()
            threading.Thread(target=send,daemon=True).start()
            out=process.stdout.read(2*1024*1024+1)
            if len(out)>2*1024*1024 or process.wait(30)!=0:raise ValueError('meter_native_failure')
            ids=json.loads(out)
            if not isinstance(ids,list) or any(not isinstance(x,int) or x<0 for x in ids):raise ValueError('meter_tokens')
            result={key:request[key] for key in ('request_id','model_identity','input_revision','epochs','use_scope')}
            result.update(output={'kind':'structured_generation','data':{'tokens':len(ids),'utf8_bytes':len(data),'tokenizer_identity':args.model_identity,'text_sha256':hashlib.sha256(data).hexdigest()}},processing_ms=round((time.perf_counter()-start)*1000),warnings=[])
            emit({'type':'result','schema_valid':True,'semantic_adoption':'unreviewed','result':result})
        except Exception as error:emit({'type':'error','request_id':request_id,'code':type(error).__name__})
        finally:
            if process:process.kill();process.close()
if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('site-packages','schema','capability','model-root','model-identity'):parser.add_argument('--'+name,required=True)
    parser.add_argument('--memory-mb',type=int,default=768)
    try:serve(parser.parse_args())
    except Exception as error:emit({'type':'fatal','code':type(error).__name__});raise SystemExit(1)
