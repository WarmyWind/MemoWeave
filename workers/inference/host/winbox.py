"""Windows AppContainer + Job Object launcher. No same-user unrestricted fallback.

Only installation/runtime/model paths receive RX ACLs for this package SID. The
broker does not grant the profile, source directories or output directories.
Reference: https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer
"""
from __future__ import annotations
import ctypes as C
from ctypes import wintypes as W
import hashlib
import msvcrt
import os
from pathlib import Path
import subprocess
import threading
import uuid
import time

if os.name != 'nt':
    raise RuntimeError('AppContainer is required for this worker build')

K=C.WinDLL('kernel32',use_last_error=True)
U=C.WinDLL('userenv',use_last_error=True)
A=C.WinDLL('advapi32',use_last_error=True)
SIZE=C.c_size_t
PTR=C.c_void_p

class SecurityAttributes(C.Structure):
    _fields_=[('length',W.DWORD),('descriptor',PTR),('inherit',W.BOOL)]
class SecurityCapabilities(C.Structure):
    _fields_=[('sid',PTR),('capabilities',PTR),('count',W.DWORD),('reserved',W.DWORD)]
class Startup(C.Structure):
    _fields_=[('cb',W.DWORD),('reserved',W.LPWSTR),('desktop',W.LPWSTR),('title',W.LPWSTR),('x',W.DWORD),('y',W.DWORD),('cx',W.DWORD),('cy',W.DWORD),('chars_x',W.DWORD),('chars_y',W.DWORD),('fill',W.DWORD),('flags',W.DWORD),('show',W.WORD),('reserved_count',W.WORD),('reserved_ptr',PTR),('stdin',W.HANDLE),('stdout',W.HANDLE),('stderr',W.HANDLE)]
class StartupEx(C.Structure):
    _fields_=[('startup',Startup),('attributes',PTR)]
class ProcessInfo(C.Structure):
    _fields_=[('process',W.HANDLE),('thread',W.HANDLE),('pid',W.DWORD),('tid',W.DWORD)]
class BasicLimits(C.Structure):
    _fields_=[('process_time',C.c_longlong),('job_time',C.c_longlong),('flags',W.DWORD),('min_working_set',SIZE),('max_working_set',SIZE),('active_processes',W.DWORD),('affinity',SIZE),('priority',W.DWORD),('scheduling',W.DWORD)]
class IoCounters(C.Structure):
    _fields_=[(name,C.c_ulonglong) for name in ('reads','writes','others','read_bytes','write_bytes','other_bytes')]
class ExtendedLimits(C.Structure):
    _fields_=[('basic',BasicLimits),('io',IoCounters),('process_memory',SIZE),('job_memory',SIZE),('peak_process',SIZE),('peak_job',SIZE)]

def api(dll,name,args,result=W.BOOL):
    fn=getattr(dll,name);fn.argtypes=args;fn.restype=result;return fn

create_profile=api(U,'CreateAppContainerProfile',[W.LPCWSTR,W.LPCWSTR,W.LPCWSTR,PTR,W.DWORD,C.POINTER(PTR)],C.c_long)
derive_sid=api(U,'DeriveAppContainerSidFromAppContainerName',[W.LPCWSTR,C.POINTER(PTR)],C.c_long)
sid_string=api(A,'ConvertSidToStringSidW',[PTR,C.POINTER(W.LPWSTR)])
free_sid=api(A,'FreeSid',[PTR],PTR)
local_free=api(K,'LocalFree',[PTR],PTR)
close=api(K,'CloseHandle',[W.HANDLE])
create_pipe=api(K,'CreatePipe',[C.POINTER(W.HANDLE),C.POINTER(W.HANDLE),C.POINTER(SecurityAttributes),W.DWORD])
set_handle=api(K,'SetHandleInformation',[W.HANDLE,W.DWORD,W.DWORD])
init_attr=api(K,'InitializeProcThreadAttributeList',[PTR,W.DWORD,W.DWORD,C.POINTER(SIZE)])
update_attr=api(K,'UpdateProcThreadAttribute',[PTR,W.DWORD,SIZE,PTR,SIZE,PTR,PTR])
delete_attr=api(K,'DeleteProcThreadAttributeList',[PTR],None)
create_process=api(K,'CreateProcessW',[W.LPCWSTR,W.LPWSTR,PTR,PTR,W.BOOL,W.DWORD,PTR,W.LPCWSTR,C.POINTER(StartupEx),C.POINTER(ProcessInfo)])
create_job=api(K,'CreateJobObjectW',[PTR,W.LPCWSTR],W.HANDLE)
set_job=api(K,'SetInformationJobObject',[W.HANDLE,C.c_int,PTR,W.DWORD])
assign_job=api(K,'AssignProcessToJobObject',[W.HANDLE,W.HANDLE])
resume=api(K,'ResumeThread',[W.HANDLE],W.DWORD)
exit_code=api(K,'GetExitCodeProcess',[W.HANDLE,C.POINTER(W.DWORD)])
wait_object=api(K,'WaitForSingleObject',[W.HANDLE,W.DWORD],W.DWORD)
kill_job=api(K,'TerminateJobObject',[W.HANDLE,W.UINT])
terminate=api(K,'TerminateProcess',[W.HANDLE,W.UINT])
current_process=api(K,'GetCurrentProcess',[],W.HANDLE)
open_token=api(A,'OpenProcessToken',[W.HANDLE,W.DWORD,C.POINTER(W.HANDLE)])
token_info=api(A,'GetTokenInformation',[W.HANDLE,C.c_int,PTR,W.DWORD,C.POINTER(W.DWORD)])
convert_sd=api(A,'ConvertStringSecurityDescriptorToSecurityDescriptorW',[W.LPCWSTR,W.DWORD,C.POINTER(PTR),C.POINTER(W.DWORD)])
create_named_pipe=api(K,'CreateNamedPipeW',[W.LPCWSTR,W.DWORD,W.DWORD,W.DWORD,W.DWORD,W.DWORD,W.DWORD,C.POINTER(SecurityAttributes)],W.HANDLE)
connect_pipe=api(K,'ConnectNamedPipe',[W.HANDLE,PTR])
write_file=api(K,'WriteFile',[W.HANDLE,PTR,W.DWORD,C.POINTER(W.DWORD),PTR])

class NamedInput:
    """Private memory-only input for native programs that accept a filename.

    Windows named pipes are kernel IPC objects. No plaintext prompt/schema file
    is created; random names and a package-specific ACL limit the client.
    """
    def __init__(self,data:bytes,sid_text:str):
        name='MemoWeave-'+uuid.uuid4().hex
        self.path='\\\\.\\pipe\\LOCAL\\'+name
        session=W.DWORD();checked(api(K,'ProcessIdToSessionId',[W.DWORD,C.POINTER(W.DWORD)])(os.getpid(),C.byref(session)))
        server_path='\\\\.\\pipe\\Sessions\\'+str(session.value)+'\\AppContainerNamedObjects\\'+sid_text+'\\'+name
        token=W.HANDLE();checked(open_token(current_process(),8,C.byref(token)))
        try:
            size=W.DWORD();token_info(token,1,None,0,C.byref(size));buffer=C.create_string_buffer(size.value)
            checked(token_info(token,1,buffer,size,C.byref(size)))
            user_sid=C.cast(buffer,C.POINTER(PTR))[0];user_text=W.LPWSTR();checked(sid_string(user_sid,C.byref(user_text)))
            user=user_text.value;local_free(C.cast(user_text,PTR))
        finally:close(token)
        sd=PTR();checked(convert_sd('D:P(A;;GA;;;'+user+')(A;;GR;;;'+sid_text+')S:(ML;;NW;;;LW)',1,C.byref(sd),None))
        try:
            sa=SecurityAttributes(C.sizeof(SecurityAttributes),sd,False)
            self.handle=create_named_pipe(server_path,2|0x80000,1|8,1,65536,0,0,C.byref(sa)) # NOWAIT + REJECT_REMOTE_CLIENTS.
            if self.handle in (None,PTR(-1).value):raise C.WinError(C.get_last_error())
        finally:local_free(sd)
        self.error=None
        def serve():
            try:
                while self.handle:
                    if connect_pipe(self.handle,None) or C.get_last_error()==535:break
                    if C.get_last_error() not in (536,232):raise C.WinError(C.get_last_error())
                    time.sleep(.01)
                if not self.handle:return
                at=0
                while self.handle and at<len(data):
                    chunk=data[at:at+65536];written=W.DWORD();buffer=C.create_string_buffer(chunk)
                    checked(write_file(self.handle,buffer,len(chunk),C.byref(written),None));at+=written.value
                    if not written.value:time.sleep(.01)
                # Leave the server handle open until the client has consumed its
                # buffered data. End-of-stream must follow a complete write.
                if self.handle:
                    api(K,'FlushFileBuffers',[W.HANDLE])(self.handle)
            except OSError as error:self.error=error.winerror
            finally:self.close()
        self.thread=threading.Thread(target=serve,daemon=True);self.thread.start()
    def close(self):
        handle=getattr(self,'handle',None)
        if handle:self.handle=None;close(handle)

_acl_lock=threading.Lock()
_granted=set()

def checked(ok):
    if not ok:raise C.WinError(C.get_last_error())
    return ok

def profile(namespace='Models'):
    if namespace not in ('Models','Imports'):raise ValueError('unknown sandbox trust domain')
    # A workspace-specific name keeps development ACLs separate from other installs.
    digest=hashlib.sha256(str(Path(__file__).resolve().parents[3]).encode()).hexdigest()[:16]
    name='MemoWeave.'+namespace+'.'+digest
    sid=PTR();result=create_profile(name,name,'Local inference: no network capabilities',None,0,C.byref(sid))
    if result<0:
        if result & 0xffffffff != 0x800700b7:raise OSError(f'CreateAppContainerProfile HRESULT {result & 0xffffffff:x}')
        result=derive_sid(name,C.byref(sid))
        if result<0:raise OSError('DeriveAppContainerSid failed')
    text=W.LPWSTR();checked(sid_string(sid,C.byref(text)))
    value=text.value;local_free(C.cast(text,PTR))
    return sid,value

def grant_read(path:Path,sid_text:str):
    path=path.resolve(strict=True)
    key=(str(path),sid_text)
    with _acl_lock:
        if key in _granted:return
        current=subprocess.run(['icacls.exe',str(path)],capture_output=True,creationflags=subprocess.CREATE_NO_WINDOW)
        if current.returncode==0 and any(sid_text.encode() in line and b'(RX)' in line and (not path.is_dir() or (b'(OI)' in line and b'(CI)' in line)) for line in current.stdout.splitlines()):
            _granted.add(key);return
        # No shell and no broad principals. Only this package gets read/execute.
        rule=f'*{sid_text}:' + ('(OI)(CI)(RX)' if path.is_dir() else '(RX)')
        result=subprocess.run(['icacls.exe',str(path),'/grant',rule],capture_output=True,creationflags=subprocess.CREATE_NO_WINDOW)
        if result.returncode:raise OSError('AppContainer runtime RX ACL unavailable')
        _granted.add(key)

class SandboxedProcess:
    def __init__(self,args:list[str],read_paths:list[Path],*,cwd:Path,memory_mb:int=1900,max_processes:int=1,environment:dict[str,str]|None=None,package_namespace:str='Models'):
        if not 64<=memory_mb<=8192 or not 1<=max_processes<=2:raise ValueError('invalid worker limit')
        self.process=None;self.job=None;self.stdin=None;self.stdout=None;self.stderr=None
        sid,sid_text=profile(package_namespace)
        handles=[];attrs=None;pi=ProcessInfo()
        try:
            for path in read_paths:grant_read(path,sid_text)
            sa=SecurityAttributes(C.sizeof(SecurityAttributes),None,True)
            pairs=[]
            for _ in range(3):
                r=W.HANDLE();w=W.HANDLE();checked(create_pipe(C.byref(r),C.byref(w),C.byref(sa),0));pairs.append((r.value,w.value));handles.extend([r.value,w.value])
            in_r,in_w=pairs[0];out_r,out_w=pairs[1];err_r,err_w=pairs[2]
            for parent in (in_w,out_r,err_r):checked(set_handle(parent,1,0))
            inherited=(W.HANDLE*3)(in_r,out_w,err_w)
            size=SIZE();init_attr(None,2,0,C.byref(size));attrs=C.create_string_buffer(size.value)
            checked(init_attr(attrs,2,0,C.byref(size)))
            caps=SecurityCapabilities(sid,None,0,0)
            checked(update_attr(attrs,0,0x20009,C.byref(caps),C.sizeof(caps),None,None))
            checked(update_attr(attrs,0,0x20002,inherited,C.sizeof(inherited),None,None))
            startup=StartupEx();startup.startup.cb=C.sizeof(StartupEx);startup.startup.flags=0x100;startup.startup.stdin=in_r;startup.startup.stdout=out_w;startup.startup.stderr=err_w;startup.attributes=C.cast(attrs,PTR)
            env={'SystemRoot':os.environ['SystemRoot'],'WINDIR':os.environ['SystemRoot'],'LOCALAPPDATA':os.environ['LOCALAPPDATA'],'PATH':str(Path(args[0]).resolve().parent)+';'+str(Path(os.environ['SystemRoot'])/'System32'),'PYTHONUTF8':'1','PYTHONIOENCODING':'utf-8','HF_HUB_OFFLINE':'1','TRANSFORMERS_OFFLINE':'1','HF_HUB_DISABLE_TELEMETRY':'1','OMP_NUM_THREADS':'4','TOKENIZERS_PARALLELISM':'false'}
            if environment:env.update(environment)
            envblock=C.create_unicode_buffer('\0'.join(k+'='+v for k,v in sorted(env.items()))+'\0\0')
            command=C.create_unicode_buffer(subprocess.list2cmdline(args))
            # Start suspended: the job limit is installed before any worker instruction runs.
            checked(create_process(str(Path(args[0]).resolve()),command,None,None,True,0x80000|0x08000000|0x400|4,envblock,str(cwd.resolve()),C.byref(startup),C.byref(pi)))
            self.process=pi.process;self.pid=pi.pid
            self.job=create_job(None,None);checked(self.job)
            limits=ExtendedLimits();limits.basic.flags=0x2000|0x100|0x8;limits.basic.active_processes=max_processes;limits.process_memory=memory_mb*1024*1024
            checked(set_job(self.job,9,C.byref(limits),C.sizeof(limits)));checked(assign_job(self.job,self.process));checked(resume(pi.thread)!=0xffffffff)
            close(pi.thread);pi.thread=None
            for child in (in_r,out_w,err_w):close(child);handles.remove(child)
            self.stdin=os.fdopen(msvcrt.open_osfhandle(in_w,os.O_WRONLY|os.O_BINARY),'wb',buffering=0);handles.remove(in_w)
            self.stdout=os.fdopen(msvcrt.open_osfhandle(out_r,os.O_RDONLY|os.O_BINARY),'rb',buffering=65536);handles.remove(out_r)
            self.stderr=os.fdopen(msvcrt.open_osfhandle(err_r,os.O_RDONLY|os.O_BINARY),'rb',buffering=65536);handles.remove(err_r)
        except BaseException:
            if self.process:terminate(self.process,125)
            self.close();raise
        finally:
            if pi.thread:close(pi.thread)
            if attrs:delete_attr(attrs)
            for handle in handles:close(handle)
            free_sid(sid)
    def poll(self):
        value=W.DWORD();checked(exit_code(self.process,C.byref(value)))
        return None if value.value==259 else value.value
    def kill(self):
        if self.job:kill_job(self.job,124)
    def wait(self,timeout:float=10):
        result=wait_object(self.process,max(0,int(timeout*1000)))
        if result==258:raise TimeoutError('worker did not exit')
        checked(result!=0xffffffff);return self.poll()
    def close(self):
        if self.job:close(self.job);self.job=None
        for field in ('stdin','stdout','stderr'):
            stream=getattr(self,field,None)
            if stream:stream.close();setattr(self,field,None)
        if self.process:close(self.process);self.process=None

