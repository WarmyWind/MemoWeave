"""Fixed relay into an Imports AppContainer, isolated from model package IPC."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import sys
import threading
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'workers/inference/host'))
from winbox import SandboxedProcess, K, api, checked, close, current_process, wait_object

class ImportProcess(SandboxedProcess):
 def close(self):
  # Failed launches also wait their actual worker, not just Job destruction.
  if self.process:
   self.kill();checked(wait_object(self.process,0xffffffff)==0)
  super().close()

def transfer_wait_handle(process,parent_pid):
 open_process=api(K,'OpenProcess',[W.DWORD,W.BOOL,W.DWORD],W.HANDLE)
 duplicate=api(K,'DuplicateHandle',[W.HANDLE,W.HANDLE,W.HANDLE,C.POINTER(W.HANDLE),W.DWORD,W.BOOL,W.DWORD])
 parent=open_process(0x40,False,parent_pid);checked(parent)
 try:
  remote=W.HANDLE();checked(duplicate(current_process(),process.process,parent,C.byref(remote),0x100000,False,0))
  return remote.value
 finally:close(parent)
def main():
 parser=argparse.ArgumentParser();parser.add_argument('--site-packages',required=True);parser.add_argument('--limits',required=True);parser.add_argument('--parent-pid',type=int,required=True);args=parser.parse_args()
 limits=json.loads(Path(args.limits).read_text(encoding='utf8'));worker=Path(__file__).with_name('worker.py');python=Path(sys.executable).resolve()
 process=ImportProcess([str(python),'-I','-B',str(worker),'--site-packages',args.site_packages,'--limits',args.limits],[python.parent,Path(args.site_packages),worker.parent,Path(args.limits)],cwd=worker.parent,memory_mb=limits['worker_memory_mb'],package_namespace='Imports')
 try:
  # Trusted control record precedes every relayed sandbox byte. The sandbox
  # receives neither the Root handle nor the parent process ID.
  remote=transfer_wait_handle(process,args.parent_pid)
  print(json.dumps({'type':'import_host_ready','control_version':1,'broker_pid':os.getpid(),'worker_pid':process.pid,'wait_handle':str(remote)}),flush=True)
 except BaseException:process.close();raise
 def send():
  try:
   line=sys.stdin.buffer.readline(limits['request_json_bytes']+1)
   if len(line)>limits['request_json_bytes']:raise ValueError('input_limit')
   pending=memoryview(line)
   while pending:
    written=process.stdin.write(pending)
    if not written:raise OSError('closed input')
    pending=pending[written:]
   process.stdin.close()
  except (OSError,ValueError):process.kill()
 def drain():
  while process.stderr.read(4096):pass
 threading.Thread(target=send,daemon=True).start();threading.Thread(target=drain,daemon=True).start()
 try:
  for line in iter(lambda:process.stdout.readline(limits['result_line_bytes']+1),b''):
   if len(line)>limits['result_line_bytes']:raise ValueError('result_limit')
   sys.stdout.buffer.write(line);sys.stdout.buffer.flush()
  return process.wait()
 finally:process.kill();process.close()
if __name__=='__main__':
 try:raise SystemExit(main())
 except Exception:print(json.dumps({'type':'fatal','code':'import_sandbox_failed'}),flush=True);raise SystemExit(1)
