"""Runs INSIDE AppContainer. Uses actual OS operations, not a policy mock."""
import ctypes
from ctypes import wintypes
import json
from pathlib import Path
import socket
import subprocess
import sys

request=json.loads(sys.stdin.buffer.readline())
result={}
token=wintypes.HANDLE();adv=ctypes.WinDLL('advapi32',use_last_error=True);kernel=ctypes.WinDLL('kernel32',use_last_error=True)
kernel.GetCurrentProcess.restype=wintypes.HANDLE
adv.OpenProcessToken.argtypes=[wintypes.HANDLE,wintypes.DWORD,ctypes.POINTER(wintypes.HANDLE)]
adv.GetTokenInformation.argtypes=[wintypes.HANDLE,ctypes.c_int,ctypes.c_void_p,wintypes.DWORD,ctypes.POINTER(wintypes.DWORD)]
kernel.CloseHandle.argtypes=[wintypes.HANDLE]
assert adv.OpenProcessToken(kernel.GetCurrentProcess(),8,ctypes.byref(token))
flag=wintypes.DWORD();size=wintypes.DWORD()
assert adv.GetTokenInformation(token,29,ctypes.byref(flag),4,ctypes.byref(size)) # TokenIsAppContainer
result['appcontainer']=bool(flag.value)
kernel.CloseHandle(token)
for label,path,mode in [('ungranted_read',request['private'],'rb'),('model_write',request['allowed'],'wb')]:
    try:
        with open(path,mode) as stream:
            if mode=='rb':stream.read(1)
        result[label]='ALLOWED'
    except PermissionError:result[label]='denied'
result['allowed_read']=Path(request['allowed']).read_bytes()==b'public model fixture'
for label,host,port in [('loopback','127.0.0.1',request['port']),('internet','1.1.1.1',443)]:
    try:
        with socket.create_connection((host,port),timeout=2):pass
        result[label]='ALLOWED'
    except OSError as error:result[label]={'denied':True,'winerror':error.winerror}
try:
    subprocess.run([sys.executable,'-c','pass'],check=True,capture_output=True)
    result['child']='ALLOWED'
except OSError as error:result['child']={'denied':True,'winerror':error.winerror}
try:
    allocation=bytearray(256*1024*1024)
    result['memory']='ALLOWED'
except MemoryError:result['memory']='limited'
print(json.dumps(result),flush=True)
