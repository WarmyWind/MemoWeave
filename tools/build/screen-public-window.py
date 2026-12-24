"""Owned Win32 fixture with hash-locked public documents and file controls."""
import argparse,ctypes as C,hashlib,json,os,sys,textwrap,time
from ctypes import wintypes as W
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'evals/modules/SCR'))
import desktop_probe as desk
p=argparse.ArgumentParser();p.add_argument('--ready',type=Path,required=True);p.add_argument('--control',type=Path,required=True);p.add_argument('--seconds',type=int,default=240);p.add_argument('--activate',action='store_true');p.add_argument('--work-note',type=Path);args=p.parse_args()
inventory=json.loads((ROOT/'evals/fixtures/public/inventory-all.json').read_text(encoding='utf8'))
documents=[]
for relative in ['microsoft-PowerToys/doc/specs/FancyZones-DCR.md','microsoft-PowerToys/doc/specs/readme.md']:
    asset=next(a for a in inventory['assets'] if a['relative_path']==relative)
    raw=(ROOT/'data/public/raw'/relative).read_bytes();assert hashlib.sha256(raw).hexdigest()==asset['sha256']
    text=raw.decode('utf-8-sig');lines=[]
    for line in text.splitlines()[:30]:lines.extend(textwrap.wrap(line,85) or [''])
    body='\r\n'.join(lines)+('\r\n'*70)+'MEMOWEAVE_OFFSCREEN_CANARY'
    documents.append({'relative_path':relative,'sha256':asset['sha256'],'body':body})
if args.work_note:
    raw=args.work_note.read_bytes();assert 0<len(raw)<16000
    documents[0]={'relative_path':'authored-controlled-work-note','sha256':hashlib.sha256(raw).hexdigest(),'body':raw.decode('utf-8-sig'),'authored_controlled_fixture':True}
user=desk.user;gdi=C.WinDLL('gdi32',use_last_error=True)
user.CreateWindowExW.argtypes=[W.DWORD,W.LPCWSTR,W.LPCWSTR,W.DWORD,C.c_int,C.c_int,C.c_int,C.c_int,W.HWND,W.HMENU,W.HINSTANCE,W.LPVOID];user.CreateWindowExW.restype=W.HWND
user.SendMessageW.argtypes=[W.HWND,W.UINT,W.WPARAM,W.LPARAM];user.SendMessageW.restype=W.LPARAM
user.SetWindowTextW.argtypes=[W.HWND,W.LPCWSTR];user.DestroyWindow.argtypes=[W.HWND]
user.NotifyWinEvent.argtypes=[W.DWORD,W.HWND,C.c_long,C.c_long]
gdi.CreateFontW.argtypes=[C.c_int]*5+[W.DWORD]*8+[W.LPCWSTR];gdi.CreateFontW.restype=W.HANDLE
gdi.DeleteObject.argtypes=[W.HANDLE]
window=user.CreateWindowExW(0,'STATIC','MemoWeave controlled work note' if args.work_note else 'MemoWeave public PowerToys document',0x10cf0000,60,50,1100,760,None,None,None,None)
peer=user.CreateWindowExW(0,'STATIC','MemoWeave ungranted public window',0x00cf0000,60,50,1100,760,None,None,None,None)
font=None;occluder=None
try:
    assert window and peer
    edit=user.CreateWindowExW(0,'EDIT',documents[0]['body'],0x50000000|0x0004|0x0040|0x0800|0x00200000,28,48,1020,620,window,None,None,None);assert edit
    font=gdi.CreateFontW(-22,0,0,0,400,0,0,0,1,0,0,0,0,'Consolas');assert font
    user.SendMessageW(edit,0x30,font,1)
    if args.activate:desk.foreground(window)
    args.ready.write_text(json.dumps({'pid':os.getpid(),'hwnd':window,'peer_hwnd':peer,'documents':[{k:v for k,v in d.items() if k!='body'} for d in documents],'public_fixture':not bool(args.work_note),'authored_controlled_fixture':bool(args.work_note)}),encoding='utf8')
    user.PeekMessageW.argtypes=[C.POINTER(W.MSG),W.HWND,W.UINT,W.UINT,W.UINT]
    user.TranslateMessage.argtypes=[C.POINTER(W.MSG)];user.DispatchMessageW.argtypes=[C.POINTER(W.MSG)];user.DispatchMessageW.restype=W.LPARAM
    message=W.MSG();last=None;end=time.monotonic()+args.seconds
    while time.monotonic()<end:
        while user.PeekMessageW(C.byref(message),None,0,0,1):user.TranslateMessage(C.byref(message));user.DispatchMessageW(C.byref(message))
        if args.control.exists():
            try:command=json.loads(args.control.read_text(encoding='utf8'))
            except (ValueError,OSError):command=None
            if command and command.get('id')!=last:
                last=command['id'];action=command['action']
                if action=='foreground':user.ShowWindow(peer,0);desk.foreground(window)
                elif action=='peer':user.SetWindowPos(window,W.HWND(-2),0,0,0,0,0x0013);desk.foreground(peer)
                elif action=='document':user.SetWindowTextW(edit,documents[int(command['index'])]['body']);user.NotifyWinEvent(0x800e,edit,-4,0)
                elif action=='minimize':user.ShowWindow(window,6)
                elif action=='occlude':
                    if not occluder:occluder=user.CreateWindowExW(0x08000008,'STATIC','MemoWeave owned opaque occlusion control',0x90000000,150,150,360,160,None,None,None,None)
                    assert occluder
                    user.SetWindowPos(occluder,W.HWND(-1),150,150,360,160,0x0010|0x0040)
                elif action=='unocclude':
                    if occluder:user.DestroyWindow(occluder);occluder=None
                elif action=='close':break
        time.sleep(.01)
finally:
    if occluder:user.DestroyWindow(occluder)
    if peer:user.DestroyWindow(peer)
    if window:user.DestroyWindow(window)
    if font:gdi.DeleteObject(font)
