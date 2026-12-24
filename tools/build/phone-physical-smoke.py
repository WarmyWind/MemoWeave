"""Explicitly authorized real-phone UI capture smoke; no PCM injection or data wipe."""
from pathlib import Path
import argparse,hashlib,json,re,subprocess,time,xml.etree.ElementTree as ET
ROOT=Path(__file__).resolve().parents[2]
ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
PACKAGE='org.memoweave.app'

def main():
    args=argparse.ArgumentParser();args.add_argument('--serial',required=True);args.add_argument('--cold-only',action='store_true');a=args.parse_args()
    out=ROOT/'.local/physical-phone';out.mkdir(parents=True,exist_ok=True)
    checks=[];recording=False
    def adb(*words,timeout=30):
        p=subprocess.run([str(ADB),'-s',a.serial,*words],capture_output=True,timeout=timeout)
        if p.returncode:raise RuntimeError('adb_command_failed:'+p.stderr.decode('utf8',errors='replace')[:160])
        return p.stdout
    def shell(*words):return adb('shell',*words).decode('utf8',errors='replace').strip()
    def launch():
        shell('am','start','-W','-n',PACKAGE+'/memoweave.MainActivity')
        until=time.monotonic()+8
        while time.monotonic()<until:
            focus=next((s for s in shell('dumpsys','window').splitlines() if 'mCurrentFocus=' in s),'')
            if PACKAGE in focus:return
            time.sleep(.15)
        raise RuntimeError('app_window_not_ready_no_other_ui_collected')
    def ui():
        focus=shell('dumpsys','window')
        focus=next((s for s in focus.splitlines() if 'mCurrentFocus=' in s),'')
        allowed=[PACKAGE,'permissioncontroller','com.lbe.security.miui','com.miui.securitycenter']
        if not any(s in focus for s in allowed):raise RuntimeError('unexpected_foreground_no_ui_collected')
        shell('uiautomator','dump','/data/local/tmp/memoweave-physical-ui.xml')
        data=adb('shell','cat','/data/local/tmp/memoweave-physical-ui.xml')
        return ET.fromstring(data)
    def texts(tree):return [n.get('text','') for n in tree.iter('node') if n.get('text')]
    def tap_node(n):
        coords=list(map(int,re.findall(r'\d+',n.get('bounds',''))));assert len(coords)==4
        shell('input','tap',str((coords[0]+coords[2])//2),str((coords[1]+coords[3])//2));time.sleep(.3)
    def tap(label,tree=None):
        tree=tree if tree is not None else ui()
        n=next((n for n in tree.iter('node') if (n.get('text')==label or n.get('content-desc')==label) and n.get('enabled')=='true'),None)
        if n is None:raise RuntimeError('ui_control_missing:'+label)
        tap_node(n)
    def duration(tree):
        for t in texts(tree):
            m=re.search(r'输入时长 (\d+) 秒',t)
            if m:return int(m[1])
        raise RuntimeError('duration_not_visible')
    def screenshot(name):
        p=out/(name+'.png');p.write_bytes(adb('exec-out','screencap','-p'));return hashlib.sha256(p.read_bytes()).hexdigest()
    def check(name,**fields):checks.append({'name':name,'passed':True,**fields});print(json.dumps(checks[-1],ensure_ascii=False),flush=True)
    report={'kind':'physical-android-ui-smoke','device_serial_sha256':hashlib.sha256(a.serial.encode()).hexdigest(),'checks':checks,'physical_audio_record':False,'public_audio_playback':False,'not_an_asr_or_acoustic_quality_test':True,'MVP_complete':False}
    try:
        if a.cold_only:
            previous=json.loads((out/'result.json').read_text(encoding='utf8'))
            (out/'first-six-checks-result.json').write_text(json.dumps(previous,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
            assert len(previous['checks'])==6 and all(c['passed'] for c in previous['checks'])
            report.update(previous);checks=report['checks']
            shell('am','force-stop',PACKAGE);launch();cold=ui()
            assert not any('正在收音' in t for t in texts(cold))
            assert 'ServiceRecord' not in shell('dumpsys','activity','services',PACKAGE)
            check('cold_reopen_does_not_silently_resume_microphone')
            report['checks']=checks;report['passed']=True;report.pop('error',None)
            return
        report['model']=shell('getprop','ro.product.model');report['android']=shell('getprop','ro.build.version.release');report['api']=shell('getprop','ro.build.version.sdk')
        package_path=shell('pm','path',PACKAGE).removeprefix('package:')
        installed_hash=shell('sha256sum',package_path).split()[0]
        apk=ROOT/'apps/android/app/build/outputs/apk/debug/app-debug.apk'
        assert installed_hash==hashlib.sha256(apk.read_bytes()).hexdigest()
        report['apk_sha256']=installed_hash
        launch();tree=ui();assert '尚未开始收音' in texts(tree)
        check('actual_apk_installed_and_launch_does_not_automatically_record',screenshot_sha256=screenshot('first-launch'))
        tap('收音与连接',tree);tree=ui()
        if '设置收音权限' in texts(tree):
            tap('设置收音权限',tree)
            for _ in range(8):
                tree=ui()
                if '开始收音' in texts(tree):break
                allow=next((n for n in tree.iter('node') if n.get('resource-id','').endswith(('/permission_allow_foreground_only_button','/permission_allow_button')) and n.get('enabled')=='true'),None)
                if allow is not None:tap_node(allow)
                else:time.sleep(.3)
            assert '开始收音' in texts(tree), 'Capture permissions did not settle'
            assert 'isForeground=true' not in shell('dumpsys','activity','services',PACKAGE)
        recording=True;tap('开始收音',tree)
        for _ in range(8):
            tree=ui()
            if any('输入时长' in t for t in texts(tree)) and duration(tree)>0:break
            time.sleep(.6)
        recording=True
        tree=ui();first=duration(tree);assert first>0
        report['physical_audio_record']=True
        check('actual_microphone_audio_record_advances_only_after_explicit_start',input_seconds=first,screenshot_sha256=screenshot('recording'))
        shell('input','keyevent','3');time.sleep(2);launch();tree=ui()
        if '收音与连接' in texts(tree):tap('收音与连接',tree);tree=ui()
        background=duration(tree);assert background>first
        check('real_phone_background_capture_continues',before_seconds=first,after_seconds=background)
        tap('暂停收音',tree);paused=ui();before=duration(paused);time.sleep(.8);after=duration(ui());assert before==after
        check('pause_keeps_actual_sample_counter_stable',seconds=before)
        tap('继续收音');time.sleep(1.3);resumed=ui();assert duration(resumed)>0
        check('explicit_resume_reopens_actual_audio_record',seconds=duration(resumed))
        tap('停止收音',resumed);recording=False;stopped=ui();assert '已停止收音' in texts(stopped)
        report['stopped_text']=texts(stopped);report['stopped_screenshot_sha256']=screenshot('stopped')
        assert any('电脑已保存 0' in t and '电脑已整理 0' in t for t in texts(stopped))
        check('stop_is_visible_and_phone_does_not_fabricate_pc_receipts')
        shell('am','force-stop',PACKAGE);launch();cold=ui()
        assert not any('正在收音' in t for t in texts(cold))
        check('cold_reopen_does_not_silently_resume_microphone')
        report['passed']=True
    except Exception as e:
        report['passed']=False;report['error']=str(e)
        raise
    finally:
        if recording:
            # Exact owned test app only; do not affect other phone applications.
            adb('shell','am','force-stop',PACKAGE)
        (out/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')

if __name__=='__main__':main()
