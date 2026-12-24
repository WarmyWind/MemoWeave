"""Freeze measured NTF-004 controls; keep failed attempts and scope limits."""
from pathlib import Path
from datetime import datetime, timezone, timedelta
import hashlib
import json
import re
import shutil
import uuid

ROOT=Path(__file__).resolve().parents[2]
BASE=ROOT/'artifacts/notifications'
FINAL=ROOT/'evals/modules/NTF/evidence/windows-reminders'
def read(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p,o):p.write_text(json.dumps(o,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
def log(name):
    raw=(ROOT/'.local'/name).read_bytes()
    value=raw.decode('utf-16') if raw.startswith((b'\xff\xfe',b'\xfe\xff')) else raw.decode('utf-8',errors='replace')
    return '\n'.join(x for x in value.splitlines() if len(x)<1400 and not any(s in x for s in ['LNK4099','linker stdout:','libopenssl_sys-']))+'\n'

def main():
    assert not FINAL.exists(),'keep immutable evidence'
    blocked=read(BASE/'native-reminders-final-blocked/metrics.json')
    allowed=read(BASE/'native-reminders-final-allowed/metrics.json')
    binary=sha(ROOT/'target/debug/memoweave-desktop.exe')
    assert blocked['passed'] and allowed['passed'] and not blocked['errors'] and not allowed['errors']
    assert len(blocked['cases'])==5 and len(allowed['cases'])==8
    assert allowed['deletion']['actual_Root_lifecycle'] and not allowed['deletion']['native_GUI_delete_button']
    assert allowed['cold_start']['actual_native_profile_reopen'] and not allowed['cold_start']['OS_started_executable']
    for name in ['native-reminders-final-blocked','native-reminders-final-allowed']:
        folder=BASE/name
        assert read(folder/'input.json')['binary_sha256']==binary
        assert read(folder/'cleanup.json')['own_shortcut_and_identity_removed']
        assert not read(folder/'cleanup.json')['global_settings_changed']
    assert not read(BASE/'native-reminders-final-blocked/blocked-history.json')['entries']
    entries=read(BASE/'native-reminders-final-allowed/allowed-history.json')['entries']
    assert sum(e['tag']==allowed['first']['token'] for e in entries)==1
    assert sum(e['tag']==allowed['allowed']['token'] for e in entries)==1
    assert len(entries)==2  # one already-shown entry for each of two generations
    assert not read(BASE/'native-reminders-final-allowed/withdrawn-history.json')['entries']
    provider=BASE/'windows-toast-final-probe'
    yes=read(provider/'allowed.json');no=read(provider/'blocked.json')
    assert yes['requests']==no['requests']==100
    assert yes['matching_OS_history_entries']==1 and no['matching_OS_history_entries']==0
    assert all(x=='AcceptedBySystem' for x in yes['deliveries'])
    assert all(x.startswith('Disabled(') for x in no['deliveries'])
    assert no['permission']=='disabled_for_application'
    tests=[('1118-ntf004-final-core-tests.log',41,31),('1117-ntf004-tsk-tests.log',50,2),('1118-ntf004-provider-tests.log',10,0)]
    for name,passed,ignored in tests:
        counts=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored',log(name))
        assert sum(int(n) for n,_,_ in counts)==passed
        assert sum(int(n) for _,_,n in counts)==ignored
    for name in ['1118-ntf004-final-strict.log','1118-ntf004-final-build.log']:
        assert 'Finished' in log(name) and 'error:' not in log(name)
    assert not json.loads(log('1118-ntf004-final-boundaries.log'))['errors']
    assert json.loads(log('1118-ntf004-final-schemas.log'))['passed']
    stage=ROOT/'.local'/('ntf004-freeze-'+uuid.uuid4().hex);stage.mkdir()
    for name in ['native-reminders-final-blocked','native-reminders-final-allowed','windows-toast-final-probe']:
        shutil.copytree(BASE/name,stage/name)
    # Retain original assertions, errors and relevant screenshots. Partial
    # successes are never upgraded to a passing whole run.
    prior=[]
    for folder in sorted(BASE.iterdir()):
        if not folder.is_dir() or folder.name in ['native-reminders-final-blocked','native-reminders-final-allowed','windows-toast-final-probe']:continue
        if not folder.name.startswith(('native-reminders','windows-toast')):continue
        files={p.name:sha(p) for p in sorted(folder.iterdir()) if p.is_file()}
        prior.append({'path':folder.relative_to(ROOT).as_posix(),'files':files})
        target=stage/'prior-attempts'/folder.name;target.mkdir(parents=True)
        for p in folder.iterdir():
            if p.is_file() and p.suffix in ['.json','.png','.log'] and p.stat().st_size<2_000_000:
                shutil.copyfile(p,target/p.name)
    write(stage/'prior-attempts.json',prior)
    logs=[n for n,_,_ in tests]+['1118-ntf004-final-strict.log','1118-ntf004-final-build.log','1118-ntf004-final-boundaries.log','1118-ntf004-final-schemas.log','1118-ntf004-final-provider-actual.log','1118-ntf004-final-native-blocked.log','1118-ntf004-final-native-allowed.log','1117-ntf004-root-tests-2.log']
    for name in logs:(stage/name).write_text(log(name),encoding='utf-8')
    paths=['crates/notifications/Cargo.toml','crates/notifications/src/lib.rs','crates/notifications/src/windows_toast.rs','crates/notifications/src/windows_toast_activation.rs','crates/notifications/src/windows_toast_registration.rs','crates/notifications/examples/windows-toast-probe.rs','crates/notifications/examples/windows-toast-history.rs','crates/app-runtime/src/desktop_reminders.rs','crates/app-runtime/src/desktop_reminder_tests.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_root_tasks.rs','crates/desktop-api/src/lib.rs','crates/tasks/tests/cases/verification_reminders.rs','apps/windows/src-tauri/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/main.tsx','apps/windows/src/features/notifications/NotificationCenter.tsx','apps/windows/src/features/notifications/SystemRemindersFeed.tsx','apps/windows/src/features/settings/SystemReminderSettings.tsx','apps/windows/src/features/tasks/TaskQueuePane.tsx','evals/modules/NTF/windows-toast.py','evals/modules/NTF/native-reminders.cjs','evals/modules/NTF/activate-toast.ps1','specs/notifications/windows-reference.json','specs/notifications/windows-reminders.md','tools/build/record-windows-reminders.py']
    write(stage/'source-sha256.json',{p:sha(ROOT/p) for p in paths})
    shutil.copyfile(ROOT/'specs/notifications/windows-reference.json',stage/'windows-reference.json')
    metrics={'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'task':'NTF-004','status':'done','native_binary_sha256':binary,'ordinary_unique_Rust_passed':101,'default_ignored_Rust':33,'explicit_compiled_fixture_functions':2,'ignored_not_run_in_this_increment':31,'native_actual_blocked_groups':blocked['cases'],'native_actual_allowed_groups':allowed['cases'],'provider_actual_repetitions_per_permission':100,'provider_OS_history_allowed':1,'provider_OS_history_blocked':0,'virtual_clock_repetitions_per_due_snooze_and_changed_generation':100,'final_wall_clock_delays_ms':{'blocked':blocked['actual_first_delivery_delay_ms'],'allowed':allowed['actual_first_delivery_delay_ms'],'changed':allowed['actual_allowed_delay_ms']},'strict_all_targets':True,'model_inference':False,'MVP_complete':False,'limits':['Observed wall-clock delays are three samples on this machine, not a latency SLA.','Task extraction and crash/corruption/concurrency inputs are explicit authored controls, not model-quality or natural work samples.','Source deletion uses the actual Root lifecycle in a bounded compiled fixture; full native user-facing deletion remains LIF/UI work.','Native cold reopen with notification startup flags and cross-process COM are measured; OS launching the executable from a banner is not claimed.','AcceptedBySystem and OS history are not proof of seeing or reading a banner.','Changing the isolated test registry Enabled value back to 1 did not refresh WinRT within ten seconds; that failed attempt remains. Permission allow/block success uses separate fresh identities.','No global OS notification setting, external message, model credential, or user source was modified.','Earlier failed registration, bootstrap, compile and driver attempts remain separate and are not converted to success.']}
    write(stage/'metrics.json',metrics)
    FINAL.parent.mkdir(parents=True,exist_ok=True);stage.rename(FINAL)
    print(json.dumps({k:metrics[k] for k in ['task','status','ordinary_unique_Rust_passed','native_binary_sha256','final_wall_clock_delays_ms','MVP_complete']}))
if __name__=='__main__':main()
