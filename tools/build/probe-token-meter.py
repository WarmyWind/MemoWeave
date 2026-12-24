"""Public 'hello' canary only. Native stderr used for local installation diagnosis."""
from pathlib import Path
import json,sys,threading,time
ROOT=Path(__file__).resolve().parents[2];sys.path.insert(0,str(ROOT/'workers/inference/host'))
from winbox import SandboxedProcess
native=ROOT/'.tools/llama';model=ROOT/'data/models/token_meter'
cmd=[str(native/'llama-tokenize.exe'),'-m',str(model/'Qwen3-4B-Q4_K_M.gguf'),'--stdin','--ids','--no-bos','--no-parse-special','--no-escape','--offline','-t','4','-c','512','-ngl','0']
started=time.perf_counter();process=SandboxedProcess(cmd,[native,model],cwd=native,memory_mb=1900,package_namespace='Models')
errors=[]
def drain():
    while block:=process.stderr.read(4096):
        if sum(map(len,errors))<128*1024:errors.append(block)
threading.Thread(target=drain,daemon=True).start()
def send():
    process.stdin.write(b'hello');process.stdin.close();process.stdin=None
threading.Thread(target=send,daemon=True).start()
try:
    out=process.stdout.read(128*1024);code=process.wait(60)
    print(json.dumps({'exit':code,'seconds':time.perf_counter()-started,'stdout':out.decode('utf8',errors='replace'),'stderr':'\n'.join(x.decode('utf8',errors='replace') for x in errors)},ensure_ascii=False))
finally:process.kill();process.close()
