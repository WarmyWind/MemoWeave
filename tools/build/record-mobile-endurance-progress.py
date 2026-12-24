"""Archive measured emulator endurance/UI evidence without claiming hardware readiness."""
from pathlib import Path
import hashlib,json,re,statistics,subprocess
ROOT=Path(__file__).resolve().parents[2];SOURCE=ROOT/'.local/android-8h-matrix';ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
def read(p):
    raw=p.read_bytes();return raw.decode('utf-16' if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else 'utf8',errors='replace')
def main():
    result=json.loads((SOURCE/'result.json').read_text());assert result['passed'] and result['minutes']==480
    control=json.loads((SOURCE/'control.json').read_text());dest=ROOT/'evals/modules/AND/evidence-progress';dest.mkdir(exist_ok=True)
    devices=[]
    for row in result['devices']:
        serial=row['serial'];events=[json.loads(s) for s in (SOURCE/(serial+'.jsonl')).read_text().splitlines()];samples=[s for s in events if s['kind']=='sample'];assert len(samples)==480
        rss=sorted(s['pss_kib']/1024 for s in samples);heartbeat=sorted(s['heartbeat_age_ms'] for s in samples)
        fingerprint=subprocess.run([str(ADB),'-s',serial,'shell','getprop','ro.build.fingerprint'],capture_output=True,check=True).stdout.decode().strip()
        devices.append({'serial':serial,'avd':next(d['avd'] for d in control['devices'] if d['serial']==serial),'fingerprint':fingerprint,'complete':row['complete'],'pss_mib':{'min':min(rss),'median':statistics.median(rss),'p95_nearest_rank':rss[int(.95*(len(rss)-1))],'max':max(rss)},'observed_snapshot_heartbeat_age_ms':{'median':statistics.median(heartbeat),'p95_nearest_rank':heartbeat[int(.95*(len(heartbeat)-1))],'max':max(heartbeat)},'observed_doze_samples':sum(s['doze'] for s in samples),'events':[e for e in events if e['kind'] not in ['sample','start','complete']]})
        for suffix in ['.jsonl','.log']:(dest/('endurance-'+serial+suffix)).write_bytes((SOURCE/(serial+suffix)).read_bytes())
    boundary=json.loads((ROOT/'.local/android-endurance-boundaries/result.json').read_text());assert boundary['actual_os_permission_revocation'] and not boundary['grant_or_relaunch_auto_started']
    ui=json.loads((ROOT/'.local/mobile-draft-restart/result.json').read_text());assert ui['draft_survived_and_explicitly_deleted']
    timeline=read(ROOT/'.local/mobile-timeline-performance-native.log');assert 'OK (1 test)' in timeline and 'AND_TIMELINE' in timeline
    report={'scope':'Two API35 emulator profiles, actual elapsed 8h. AudioRecord with host mic disabled; separate public PCM replay every 5min through actual VAD/Opus/Keystore. No physical phone/battery/OEM/bluetooth/telephone-call claim.','started_utc':control['started_utc'],'frozen_endurance_apk_sha256':control['apk_sha256'],'devices':devices,'native_os_boundary':boundary,'current_ui_result':ui,'snapshot_heartbeat_limit':'Probe snapshots CaptureState before separate public replay work, then measures snapshot age afterward; elevated values during replay are not proof that the production recording heartbeat stalled.','physical_energy_comparison':'Not measurable as a physical phone on emulator; no enabled/disabled phone battery delta claimed.'}
    (dest/'endurance-and-ui-metrics.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['calendar-and-keystore-font-1.5','save-pause-tabs','after-force-stop']:
        p=ROOT/'.local/mobile-draft-restart'/(name+'.log');text=read(p);assert 'OK (' in text and 'FAILURES' not in text;(dest/(name+'.log')).write_text(text,encoding='utf8')
    (dest/'timeline-300-native.log').write_text(timeline,encoding='utf8')
    (dest/'calendar-font-1.5.png').write_bytes((ROOT/'.local/mobile-draft-restart/calendar-font-1.5.png').read_bytes())
    paths=[p for p in (ROOT/'apps/android/app/src/main/java/memoweave/ui').rglob('*.kt')]+[ROOT/'apps/android/app/src/main/java/memoweave/MainActivity.kt',ROOT/'apps/android/app/src/androidTest/java/memoweave/MobileWorkspaceTest.kt',ROOT/'apps/android/app/src/androidTest/java/memoweave/QuestionDraftUiTest.kt',ROOT/'apps/android/app/src/androidTest/java/memoweave/LocalTimelineReaderTest.kt']
    (dest/'mobile-source-sha256.json').write_text(json.dumps({p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
    (ROOT/'specs/android/supported-devices.json').write_text(json.dumps({'version':1,'mvp_scope':'Android emulator development first, explicitly requested by user. Physical phone validation pending.','profiles':devices,'actual_8h_capture_and_public_codec':True,'physical_phone_approved':False,'battery_delta_verified':False,'bluetooth_and_oem_power_verified':False,'telephone_audio_contention_verified':False},ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'emulator_8h_passed':2,'native_ui_and_draft_restart_passed':True,'timeline_public_simulations':300,'AND004_AND005_acceptance':'still pending remaining scope; no physical or authority-view claim'}))
if __name__=='__main__':main()
