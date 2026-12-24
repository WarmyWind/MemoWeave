"""Diagnose a built Windows binary against system DLL exports, without launching it."""
from pathlib import Path
import ctypes, re

def main():
    kernel=ctypes.WinDLL('kernel32',use_last_error=True)
    kernel.LoadLibraryExW.argtypes=[ctypes.c_wchar_p,ctypes.c_void_p,ctypes.c_uint32]
    kernel.LoadLibraryExW.restype=ctypes.c_void_p
    kernel.GetProcAddress.argtypes=[ctypes.c_void_p,ctypes.c_char_p]
    kernel.GetProcAddress.restype=ctypes.c_void_p
    kernel.FreeLibrary.argtypes=[ctypes.c_void_p]
    current=None;handle=None;missing=[]
    for line in Path('.local/uiw-native-imports.log').read_text(encoding='utf8').splitlines():
        dll=re.fullmatch(r'\s{4}(\S+\.dll)\s*',line,re.I)
        if dll:
            if handle:kernel.FreeLibrary(handle)
            current=dll[1];handle=kernel.LoadLibraryExW(current,None,0x800)
            if not handle:missing.append((current,'load_failed',ctypes.get_last_error()))
        elif handle and (symbol:=re.fullmatch(r'\s+[0-9A-F]+ (\w+)\s*',line)):
            if not kernel.GetProcAddress(handle,symbol[1].encode('ascii')):missing.append((current,symbol[1]))
    if handle:kernel.FreeLibrary(handle)
    print(missing)
if __name__=='__main__':main()
