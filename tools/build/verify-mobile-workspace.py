"""Native emulator page tests, gated on both pinned 8h probes finishing."""
from pathlib import Path
import hashlib,json,subprocess,time,sys
ROOT=Path(__file__).resolve().parents[2];ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe';SERIAL='emulator-5556';DEST=ROOT/'.local/mobile-workspace-native';DEST.mkdir(exist_ok=True)
def adb(*args,timeout=45):return subprocess.run([str(ADB),'-s',SERIAL,*args],cwd=ROOT,capture_output=True,check=True,timeout=timeout)
def main():
    result=ROOT/'.local/android-8h-matrix/result.json';start=time.monotonic()
    while not result.exists():
        assert time.monotonic()-start<600,'Both endurance results must exist before installing';time.sleep(5)
    matrix=json.loads(result.read_text());assert matrix['passed'] and matrix['minutes']==480 and all(row['passed'] for row in matrix['devices'])
    apks=[ROOT/'apps/android/app/build/outputs/apk/debug/app-debug.apk',ROOT/'apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk'];trace={'serial':SERIAL,'apk_sha256':{p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in apks},'endurance_result_sha256':hashlib.sha256(result.read_bytes()).hexdigest(),'scope':'Native emulator UI/Keystore test after both endurance runs; no physical phone claim'}
    for p in apks:adb('install','-r',str(p),timeout=90)
    adb('emu','avd','hostmicon','off');adb('shell','input','keyevent','224');adb('shell','input','keyevent','82')
    (DEST/'trace.json').write_text(json.dumps(trace,indent=2)+'\n',encoding='utf8')
    print('Running actual MobileWorkspaceTest on emulator-5556 after both 8h results',flush=True)
    run=adb('shell','am','instrument','-w','-r','-e','class','memoweave.MobileWorkspaceTest','org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner',timeout=240);log=run.stdout.decode('utf8',errors='replace');(DEST/'instrumentation.log').write_text(log,encoding='utf8')
    (DEST/'after-calendar.png').write_bytes(adb('exec-out','screencap','-p').stdout)
    assert 'OK (2 tests)' in log and 'FAILURES' not in log,log
    print(json.dumps({'actual_mobile_workspace_tests':2,'passed':True,'trace':str(DEST/'trace.json')}),flush=True)
if __name__=='__main__':main()
