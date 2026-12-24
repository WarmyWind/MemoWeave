"""Install and inspect only MemoWeave's emulator application; no host microphone capture."""
from pathlib import Path
import json
import subprocess
import time
import xml.etree.ElementTree as ET
import re
import os

ROOT=Path(__file__).resolve().parents[2]
ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
PACKAGE='org.memoweave.app'
DEST=ROOT/'.local'/('android-shell-probe-qa' if os.environ.get('MEMOWEAVE_ANDROID_SERIAL')=='emulator-5556' else 'android-shell-probe')


def adb(*args,timeout=30):
    return subprocess.run([str(ADB),'-s',os.environ.get('MEMOWEAVE_ANDROID_SERIAL','emulator-5554'),*args],capture_output=True,timeout=timeout,check=True)
def shell(*args):return adb('shell',*args).stdout.decode('utf8',errors='replace')
def screen(name):
    (DEST/name).write_bytes(adb('exec-out','screencap','-p').stdout)
def tree():
    shell('uiautomator','dump','/data/local/tmp/memoweave-ui.xml')
    return ET.fromstring(shell('cat','/data/local/tmp/memoweave-ui.xml'))
def click(text):
    for node in tree().iter('node'):
        if node.get('text')==text:
            coords=list(map(int,re.findall(r'\d+',node.get('bounds',''))));assert len(coords)==4
            shell('input','tap',str((coords[0]+coords[2])//2),str((coords[1]+coords[3])//2));return
    raise AssertionError(f'App button unavailable: {text}')
def launch():
    shell('am','start','-W','-n',PACKAGE+'/memoweave.MainActivity')
def no_capture():
    text=shell('dumpsys','activity','services',PACKAGE)
    assert 'isForeground=true' not in text,text


def main():
    DEST.mkdir(parents=True,exist_ok=True)
    deadline=time.monotonic()+120
    while time.monotonic()<deadline:
        try:
            if shell('getprop','sys.boot_completed').strip()=='1':break
        except (subprocess.SubprocessError,TimeoutError):pass
        time.sleep(1)
    else:raise RuntimeError('Emulator did not complete Android framework boot')
    shell('input','keyevent','224');shell('input','keyevent','82')
    for relative in ['apps/android/app/build/outputs/apk/debug/app-debug.apk','apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk']:
        adb('install','-r',str(ROOT/relative),timeout=60)
    result=adb('shell','am','instrument','-w','-r','-e','class','memoweave.CaptureProbeTest',PACKAGE+'.test/androidx.test.runner.AndroidJUnitRunner',timeout=90)
    log=result.stdout.decode('utf8',errors='replace');(DEST/'instrumentation.log').write_text(log,encoding='utf8')
    assert 'OK (2 tests)' in log,log
    shell('am','force-stop',PACKAGE)
    shell('pm','revoke',PACKAGE,'android.permission.RECORD_AUDIO')
    launch();no_capture();screen('permission-not-started.png')
    assert '设置收音权限' in ET.tostring(tree(),encoding='unicode')
    shell('am','force-stop',PACKAGE)
    shell('pm','grant',PACKAGE,'android.permission.RECORD_AUDIO')
    shell('pm','grant',PACKAGE,'android.permission.POST_NOTIFICATIONS')
    launch();click('开始收音');time.sleep(2)
    before=shell('dumpsys','activity','services',PACKAGE);assert 'isForeground=true' in before
    screen('recording.png');shell('am','force-stop',PACKAGE);launch();no_capture();screen('force-stop-reopened.png')
    assert '上次收音已中断' in ET.tostring(tree(),encoding='unicode')
    shell('am','force-stop',PACKAGE);shell('pm','revoke',PACKAGE,'android.permission.POST_NOTIFICATIONS');launch();click('设置收音权限');time.sleep(1);no_capture()
    # The OS may present the explicit notification permission dialog. Rejection does not start audio.
    shell('am','force-stop',PACKAGE)
    result={'emulator':adb('emu','avd','name').stdout.decode('utf8').splitlines()[0].strip(),'fingerprint':shell('getprop','ro.build.fingerprint').strip(),'instrumentation_tests':2,'actual_audio_record':True,'force_stop_auto_restart':False,'missing_notification_no_capture':True,'host_microphone':'disabled'}
    (DEST/'result.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps(result))


if __name__=='__main__':main()
