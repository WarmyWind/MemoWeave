"""Exercise actual UI draft/pause/restart and enlarged calendar on QA emulator."""
from pathlib import Path
import json,subprocess,time,hashlib
ROOT=Path(__file__).resolve().parents[2];ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe';SERIAL='emulator-5556';DEST=ROOT/'.local/mobile-draft-restart';DEST.mkdir(exist_ok=True)
def adb(*args,timeout=45):return subprocess.run([str(ADB),'-s',SERIAL,*args],capture_output=True,check=True,timeout=timeout)
def run(method,name,tests=1):
    output=adb('shell','am','instrument','-w','-r','-e','class',method,'org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner',timeout=240).stdout
    text=output.decode('utf8',errors='replace');(DEST/(name+'.log')).write_text(text,encoding='utf8');assert f'OK ({tests} test'+('s)' if tests!=1 else ')') in text and 'FAILURES' not in text,text
def main():
    assert json.loads((ROOT/'.local/android-8h-matrix/result.json').read_text())['passed']
    previous=DEST/'result.json'
    if previous.exists():
        raw=previous.read_bytes();(DEST/('previous-result-'+hashlib.sha256(raw).hexdigest()[:12]+'.json')).write_bytes(raw);previous.unlink()
    apks=[ROOT/'apps/android/app/build/outputs/apk/debug/app-debug.apk',ROOT/'apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk']
    for p in apks:adb('install','-r',str(p),timeout=90)
    old=adb('shell','settings','get','system','font_scale').stdout.decode().strip()
    try:
        adb('shell','settings','put','system','font_scale','1.5')
        run('memoweave.MobileWorkspaceTest','calendar-and-keystore-font-1.5',2)
        (DEST/'calendar-font-1.5.png').write_bytes(adb('exec-out','run-as','org.memoweave.app','cat','cache/calendar-public-2024-02.png').stdout)
        adb('shell','settings','put','system','font_scale','1.0')
        run('memoweave.QuestionDraftUiTest#savePublicQuestionPauseAndSwitchWithoutDispatch','save-pause-tabs')
        adb('shell','am','force-stop','org.memoweave.app')
        run('memoweave.QuestionDraftUiTest#recoverPublicDraftAfterHostForceStopAndDeleteExplicitly','after-force-stop')
        result={'serial':SERIAL,'actual_native_ui':True,'calendar_and_keystore_enlarged_font_tests':2,'actual_pause_tabs_reconnect':True,'actual_host_force_stop_between_tests':True,'draft_survived_and_explicitly_deleted':True,'remote_send_capability':False,'apks':{p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in apks}}
        (DEST/'result.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');print(json.dumps(result))
    finally:
        if old=='null':adb('shell','settings','delete','system','font_scale')
        else:adb('shell','settings','put','system','font_scale',old)
if __name__=='__main__':main()
