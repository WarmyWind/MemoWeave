"""Windows process-tree containment, not a filesystem/network sandbox.

Codex needs its existing authentication and model route. Native agent tools are
disabled separately. Start suspended, install the Job, then resume: descendants
cannot escape cleanup by racing an after-start assignment.
"""
import ctypes as C
from ctypes import wintypes as W
import msvcrt
import os
from pathlib import Path
import re
import subprocess
import tomllib

if os.name!='nt':raise RuntimeError('Windows execution process containment required')
K=C.WinDLL('kernel32',use_last_error=True);PTR=C.c_void_p;SIZE=C.c_size_t
class Security(C.Structure):_fields_=[('length',W.DWORD),('descriptor',PTR),('inherit',W.BOOL)]
class Startup(C.Structure):
    _fields_=[('cb',W.DWORD),('reserved',W.LPWSTR),('desktop',W.LPWSTR),('title',W.LPWSTR),('x',W.DWORD),('y',W.DWORD),('cx',W.DWORD),('cy',W.DWORD),('chars_x',W.DWORD),('chars_y',W.DWORD),('fill',W.DWORD),('flags',W.DWORD),('show',W.WORD),('reserved_count',W.WORD),('reserved_ptr',PTR),('stdin',W.HANDLE),('stdout',W.HANDLE),('stderr',W.HANDLE)]
class StartupEx(C.Structure):_fields_=[('startup',Startup),('attributes',PTR)]
class ProcessInfo(C.Structure):_fields_=[('process',W.HANDLE),('thread',W.HANDLE),('pid',W.DWORD),('tid',W.DWORD)]
class Limits(C.Structure):
    _fields_=[('process_time',C.c_longlong),('job_time',C.c_longlong),('flags',W.DWORD),('min_working_set',SIZE),('max_working_set',SIZE),('active_processes',W.DWORD),('affinity',SIZE),('priority',W.DWORD),('scheduling',W.DWORD)]
class Io(C.Structure):_fields_=[(name,C.c_ulonglong) for name in ('reads','writes','others','read_bytes','write_bytes','other_bytes')]
class Extended(C.Structure):_fields_=[('basic',Limits),('io',Io),('process_memory',SIZE),('job_memory',SIZE),('peak_process',SIZE),('peak_job',SIZE)]
def api(name,args,result=W.BOOL):
    fn=getattr(K,name);fn.argtypes=args;fn.restype=result;return fn
create_pipe=api('CreatePipe',[C.POINTER(W.HANDLE),C.POINTER(W.HANDLE),C.POINTER(Security),W.DWORD])
set_handle=api('SetHandleInformation',[W.HANDLE,W.DWORD,W.DWORD])
init_attr=api('InitializeProcThreadAttributeList',[PTR,W.DWORD,W.DWORD,C.POINTER(SIZE)])
update_attr=api('UpdateProcThreadAttribute',[PTR,W.DWORD,SIZE,PTR,SIZE,PTR,PTR])
delete_attr=api('DeleteProcThreadAttributeList',[PTR],None)
create_process=api('CreateProcessW',[W.LPCWSTR,W.LPWSTR,PTR,PTR,W.BOOL,W.DWORD,PTR,W.LPCWSTR,C.POINTER(StartupEx),C.POINTER(ProcessInfo)])
create_job=api('CreateJobObjectW',[PTR,W.LPCWSTR],W.HANDLE)
set_job=api('SetInformationJobObject',[W.HANDLE,C.c_int,PTR,W.DWORD])
assign_job=api('AssignProcessToJobObject',[W.HANDLE,W.HANDLE])
resume=api('ResumeThread',[W.HANDLE],W.DWORD)
close_handle=api('CloseHandle',[W.HANDLE])
kill_job=api('TerminateJobObject',[W.HANDLE,W.UINT])
exit_code=api('GetExitCodeProcess',[W.HANDLE,C.POINTER(W.DWORD)])
wait=api('WaitForSingleObject',[W.HANDLE,W.DWORD],W.DWORD)
terminate=api('TerminateProcess',[W.HANDLE,W.UINT])
def checked(ok):
    if not ok:raise C.WinError(C.get_last_error())
    return ok

class JobProcess:
    def __init__(self,args,cwd,environment,*,max_processes=4,max_memory_mb=1024):
        self.process=None;self.job=None;self.stdin=None;self.stdout=None;self.stderr=None
        handles=[];attributes=None;info=ProcessInfo()
        try:
            pairs=[];security=Security(C.sizeof(Security),None,True)
            for _ in range(3):
                r=W.HANDLE();w=W.HANDLE();checked(create_pipe(C.byref(r),C.byref(w),C.byref(security),0))
                pairs.append((r.value,w.value));handles.extend([r.value,w.value])
            ir,iw=pairs[0];orr,ow=pairs[1];er,ew=pairs[2]
            for handle in (iw,orr,er):checked(set_handle(handle,1,0))
            inherited=(W.HANDLE*3)(ir,ow,ew);size=SIZE();init_attr(None,1,0,C.byref(size));attributes=C.create_string_buffer(size.value)
            checked(init_attr(attributes,1,0,C.byref(size)))
            checked(update_attr(attributes,0,0x20002,inherited,C.sizeof(inherited),None,None))
            startup=StartupEx();startup.startup.cb=C.sizeof(StartupEx);startup.startup.flags=0x100
            startup.startup.stdin=ir;startup.startup.stdout=ow;startup.startup.stderr=ew;startup.attributes=C.cast(attributes,PTR)
            env=C.create_unicode_buffer('\0'.join(k+'='+v for k,v in sorted(environment.items(),key=lambda kv:kv[0].upper()))+'\0\0')
            line=C.create_unicode_buffer(subprocess.list2cmdline(args))
            checked(create_process(str(Path(args[0]).resolve()),line,None,None,True,0x80000|0x08000000|0x400|4,env,str(Path(cwd).resolve()),C.byref(startup),C.byref(info)))
            self.process=info.process;self.pid=info.pid;self.job=create_job(None,None);checked(self.job)
            limits=Extended();limits.basic.flags=0x2000|0x100|0x8;limits.basic.active_processes=max_processes;limits.process_memory=max_memory_mb<<20
            checked(set_job(self.job,9,C.byref(limits),C.sizeof(limits)));checked(assign_job(self.job,self.process))
            checked(resume(info.thread)!=0xffffffff);close_handle(info.thread);info.thread=None
            for child in (ir,ow,ew):close_handle(child);handles.remove(child)
            for name,handle,flags,mode,buffer in [('stdin',iw,os.O_WRONLY,'wb',0),('stdout',orr,os.O_RDONLY,'rb',65536),('stderr',er,os.O_RDONLY,'rb',65536)]:
                setattr(self,name,os.fdopen(msvcrt.open_osfhandle(handle,flags|os.O_BINARY),mode,buffering=buffer));handles.remove(handle)
        except BaseException:
            if self.process:terminate(self.process,125)
            self.close();raise
        finally:
            if info.thread:close_handle(info.thread)
            if attributes:delete_attr(attributes)
            for handle in handles:close_handle(handle)
    def poll(self):
        value=W.DWORD();checked(exit_code(self.process,C.byref(value)));return None if value.value==259 else value.value
    def terminate(self):
        if self.job:checked(kill_job(self.job,124))
    def kill(self):self.terminate()
    def wait(self,timeout=5):
        result=wait(self.process,int(max(0,timeout)*1000))
        if result==258:raise subprocess.TimeoutExpired('execution-process',timeout)
        checked(result!=0xffffffff);return self.poll()
    def close(self):
        if self.job:close_handle(self.job);self.job=None
        for name in ('stdin','stdout','stderr'):
            stream=getattr(self,name,None)
            if stream:
                try:stream.close()
                except (OSError,ValueError):pass
                setattr(self,name,None)
        if self.process:close_handle(self.process);self.process=None

_ENV_KEY_RE=re.compile(r'^[A-Za-z_][A-Za-z0-9_]{0,127}$')
def configured_provider_env_keys():
    home=os.environ.get('CODEX_HOME')
    if not home:
        base=os.environ.get('USERPROFILE') or os.environ.get('HOME')
        if not base:return set()
        home=str(Path(base)/'.codex')
    path=Path(home)
    if not path.is_absolute() or str(path).startswith('\\\\'):return set()
    cfg_path=path/'config.toml'
    try:
        st=cfg_path.lstat()
        if st.st_size>256<<10 or not cfg_path.is_file():return set()
        data=tomllib.loads(cfg_path.read_text(encoding='utf8'))
    except (OSError,UnicodeDecodeError,tomllib.TOMLDecodeError):
        return set()
    keys=set()
    providers=data.get('model_providers')
    if isinstance(providers,dict):
        for entry in providers.values():
            if not isinstance(entry,dict):continue
            ek=entry.get('env_key')
            if isinstance(ek,str) and _ENV_KEY_RE.fullmatch(ek):keys.add(ek.upper())
            headers=entry.get('env_http_headers')
            if isinstance(headers,dict):
                for hv in headers.values():
                    if isinstance(hv,str) and _ENV_KEY_RE.fullmatch(hv):keys.add(hv.upper())
    return keys

def child_environment():
    permitted={'SYSTEMROOT','WINDIR','LOCALAPPDATA','APPDATA','USERPROFILE','HOMEDRIVE','HOMEPATH','PATH','PATHEXT','TEMP','TMP',
        'CODEX_HOME','OPENAI_API_KEY','CODEX_API_KEY','OPENAI_BASE_URL',
        'GEMINI_API_KEY','GOOGLE_API_KEY','GOOGLE_CLOUD_PROJECT','GOOGLE_APPLICATION_CREDENTIALS','AGY_HOME',
        'HERMES_HOME','PI_CODING_AGENT_DIR','PI_TELEMETRY','PI_OFFLINE',
        'HTTP_PROXY','HTTPS_PROXY','ALL_PROXY','NO_PROXY'}|configured_provider_env_keys()
    return {k:v for k,v in os.environ.items() if k.upper() in permitted}
