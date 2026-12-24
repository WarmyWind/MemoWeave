"""Post-endurance actual Android OS revocation and process-death recovery.
Operates only on the explicit QA emulator, with host microphone disabled.
"""
from pathlib import Path
import importlib.util,json,os,time,xml.etree.ElementTree as ET
ROOT=Path(__file__).resolve().parents[2];os.environ['MEMOWEAVE_ANDROID_SERIAL']='emulator-5556'
spec=importlib.util.spec_from_file_location('android_probe',ROOT/'tools/build/android-probe.py');p=importlib.util.module_from_spec(spec);spec.loader.exec_module(p)
DEST=ROOT/'.local/android-endurance-boundaries';DEST.mkdir(exist_ok=True)
def foreground():return 'isForeground=true' in p.shell('dumpsys','activity','services',p.PACKAGE)
def await_value(expected,seconds=8):
    deadline=time.monotonic()+seconds
    while time.monotonic()<deadline:
        if foreground()==expected:return
        time.sleep(.1)
    raise AssertionError(f'foreground state did not become {expected}')
def main():
    result=json.loads((ROOT/'.local/android-8h-matrix/result.json').read_text());assert result['passed'] and result['minutes']==480
    p.adb('emu','avd','hostmicon','off');p.shell('input','keyevent','224');p.shell('input','keyevent','82')
    p.shell('am','force-stop',p.PACKAGE)
    for permission in ['RECORD_AUDIO','POST_NOTIFICATIONS']:p.shell('pm','grant',p.PACKAGE,'android.permission.'+permission)
    p.launch();await_value(False);p.click('开始收音');await_value(True);time.sleep(1)
    began=time.monotonic();p.shell('pm','revoke',p.PACKAGE,'android.permission.RECORD_AUDIO');await_value(False);revoke_ms=(time.monotonic()-began)*1000
    p.launch();await_value(False);p.screen('after-native-revoke.png');state=ET.tostring(p.tree(),encoding='unicode');assert '上次收音已中断' in state or '麦克风' in state
    # A grant and launch alone must never resume the previous microphone stream.
    p.shell('pm','grant',p.PACKAGE,'android.permission.RECORD_AUDIO');p.launch();time.sleep(.5);await_value(False)
    p.click('开始收音');await_value(True);time.sleep(.5)
    p.shell('am','force-stop',p.PACKAGE);p.launch();time.sleep(.5);await_value(False);assert '上次收音已中断' in ET.tostring(p.tree(),encoding='unicode');p.screen('after-native-process-death.png')
    p.click('开始收音');await_value(True);p.click('停止收音');await_value(False)
    report={'serial':'emulator-5556','actual_os_permission_revocation':True,'actual_force_stop':True,'grant_or_relaunch_auto_started':False,'explicit_visible_gesture_resumed':True,'native_revoke_observed_ms':revoke_ms,'host_microphone':False,'physical_battery_oem_bluetooth_tested':False}
    (DEST/'result.json').write_text(json.dumps(report,indent=2)+'\n',encoding='utf8');print(json.dumps(report))
if __name__=='__main__':main()
