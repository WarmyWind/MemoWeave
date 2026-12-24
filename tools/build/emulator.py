"""Boot a project-local Android 35 AVD with host microphone/cameras disabled."""
import os
from pathlib import Path
import subprocess
import time

ROOT=Path(__file__).resolve().parents[2]
avdroot=ROOT/'.tools/avd';avdroot.mkdir(parents=True,exist_ok=True)
name='MemoWeave_API35'
avd=avdroot/(name+'.avd')
config=avd/'config.ini'
if not config.exists():raise RuntimeError('Create the AVD with avdmanager before booting')
values={}
for line in config.read_text(encoding='utf8').splitlines():
    if '=' in line:
        k,v=line.split('=',1);values[k]=v
values.update({'avd.id':name,'avd.name':name,'hw.audioInput':'no','hw.camera.back':'none','hw.camera.front':'none','hw.gpu.enabled':'yes','hw.gpu.mode':'swiftshader_indirect','disk.dataPartition.size':'2G','hw.cpu.ncore':'2','hw.ramSize':'2048','showDeviceFrame':'no'})
config.write_text('\n'.join(k+'='+v for k,v in values.items())+'\n',encoding='utf8')
(avdroot/(name+'.ini')).write_text(f'avd.ini.encoding=UTF-8\npath={avd}\ntarget=android-35\n',encoding='utf8')
env=os.environ.copy();env['ANDROID_AVD_HOME']=str(avdroot);env['ANDROID_HOME']=str(ROOT/'.tools/android-sdk')
logpath=ROOT/'.local/emulator.log'
with logpath.open('w',encoding='utf8') as log:
    process=subprocess.Popen([str(ROOT/'.tools/android-sdk/emulator/emulator.exe'),'-avd',name,'-port','5554','-no-window','-no-audio','-no-boot-anim','-no-snapshot','-no-metrics','-gpu','swiftshader_indirect','-memory','2048','-cores','2'],env=env,stdout=log,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
    (ROOT/'.local/emulator.pid').write_text(str(process.pid),encoding='ascii')
print(f'Emulator PID {process.pid}; log {logpath}')
