"""Create a second, isolated emulator profile for public-data pipeline tests."""
from pathlib import Path
import importlib.util,os,subprocess
ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('build_environment',ROOT/'tools/build/run.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
env=module.environment();env['ANDROID_AVD_HOME']=str(ROOT/'.tools/avd')
name='MemoWeave_QA_API35'
if not (ROOT/f'.tools/avd/{name}.avd').exists():
    subprocess.run([str(ROOT/'.tools/android-sdk/cmdline-tools/latest/bin/avdmanager.bat'),'create','avd','--name',name,'--package','system-images;android-35;google_apis;x86_64','--device','pixel_4'],input='no\n',text=True,cwd=ROOT,env=env,check=True,stdout=subprocess.DEVNULL)
    config=ROOT/f'.tools/avd/{name}.avd/config.ini'
    content=config.read_text(encoding='utf8').replace('hw.audioInput=yes','hw.audioInput=no').replace('hw.audioInput = yes','hw.audioInput = no')
    config.write_text(content,encoding='utf8')
with (ROOT/'.local/emulator-qa.log').open('w',encoding='utf8') as log:
    process=subprocess.Popen([str(ROOT/'.tools/android-sdk/emulator/emulator.exe'),'-avd',name,'-port','5556','-no-window','-no-snapshot','-no-boot-anim','-memory','4096','-cores','4','-gpu','host','-camera-back','none','-camera-front','none'],env=env,cwd=ROOT,stdout=log,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
print(process.pid)
