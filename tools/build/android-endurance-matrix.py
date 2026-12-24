"""Pin APKs and run two real 8h emulator probes concurrently; no physical phone or host microphone."""
from pathlib import Path
import argparse,hashlib,json,os,re,subprocess,time,uuid
ROOT=Path(__file__).resolve().parents[2];ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe';DEST=ROOT/'.local/android-8h-matrix'
def adb(serial,*args,timeout=45):
    return subprocess.run([str(ADB),'-s',serial,*args],capture_output=True,check=True,timeout=timeout)
def main():
    parser=argparse.ArgumentParser();parser.add_argument('--minutes',type=int,default=480);args=parser.parse_args();assert 1<=args.minutes<=480
    DEST.mkdir(parents=True,exist_ok=True);assert not (DEST/'control.json').exists(),'Existing run must be reviewed before replacing evidence'
    names={'emulator-5554':'MemoWeave_API35','emulator-5556':'MemoWeave_QA_API35'};apks=['apps/android/app/build/outputs/apk/debug/app-debug.apk','apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk']
    digests={name:hashlib.sha256((ROOT/name).read_bytes()).hexdigest() for name in apks};jobs=[];started=time.monotonic()
    control={'pid':os.getpid(),'started_utc':time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime()),'minutes':args.minutes,'apk_sha256':digests,'scope':'Two Android API35 emulator profiles; real elapsed time; actual AudioRecord silence with host mic off plus separate public VAD/Opus/AEAD replay; no phone battery/OEM/natural acoustic claim','devices':[]}
    try:
        for serial,expected in names.items():
            avd=adb(serial,'emu','avd','name').stdout.decode().splitlines()[0].strip();assert avd==expected,(serial,avd)
            adb(serial,'emu','avd','hostmicon','off');adb(serial,'shell','am','force-stop','org.memoweave.app')
            for apk in apks:adb(serial,'install','-r',str(ROOT/apk),timeout=90)
            run=str(uuid.uuid4());path=DEST/(serial+'.log');output=path.open('wb')
            command=[str(ADB),'-s',serial,'shell','am','instrument','-w','-r','-e','class','memoweave.EnduranceTest','-e','duration_minutes',str(args.minutes),'-e','run_id',run,'org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner']
            process=subprocess.Popen(command,stdout=output,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
            jobs.append((serial,run,process,output));control['devices'].append({'serial':serial,'avd':avd,'run_id':run,'adb_pid':process.pid})
        (DEST/'control.json').write_text(json.dumps(control,indent=2)+'\n',encoding='utf8');print(json.dumps(control),flush=True)
        while any(process.poll() is None for _,_,process,_ in jobs):
            assert time.monotonic()-started<(args.minutes*60+240),'Endurance deadline exceeded'
            for serial,run,process,output in jobs:
                if process.poll() is not None:continue
                try:
                    raw=adb(serial,'shell','run-as','org.memoweave.app','cat',f'cache/endurance-{run}.jsonl',timeout=15).stdout
                    (DEST/(serial+'.jsonl')).write_bytes(raw)
                    rows=[json.loads(l) for l in raw.decode('utf8').splitlines() if l.strip()];last=rows[-1]
                    (DEST/(serial+'-status.json')).write_text(json.dumps({'host_elapsed_seconds':round(time.monotonic()-started,3),'last':last},indent=2)+'\n',encoding='utf8')
                    print(json.dumps({'serial':serial,'last':last}),flush=True)
                except (subprocess.SubprocessError,ValueError,IndexError) as error:print(json.dumps({'serial':serial,'progress_read':type(error).__name__}),flush=True)
            # Short waits keep this helper responsive to termination and do not block the agent's tool loop.
            for _ in range(60):
                if all(p.poll() is not None for _,_,p,_ in jobs):break
                time.sleep(1)
        result={'passed':True,'minutes':args.minutes,'devices':[]}
        for serial,run,process,output in jobs:
            output.flush();content=(DEST/(serial+'.log')).read_text(encoding='utf8',errors='replace')
            raw=adb(serial,'shell','run-as','org.memoweave.app','cat',f'cache/endurance-{run}.jsonl').stdout;(DEST/(serial+'.jsonl')).write_bytes(raw)
            rows=[json.loads(l) for l in raw.decode().splitlines() if l.strip()];complete=next((r for r in rows if r['kind']=='complete'),None)
            passed=process.returncode==0 and 'OK (1 test)' in content and complete is not None and complete['elapsed_ms']>=args.minutes*60000
            result['devices'].append({'serial':serial,'passed':passed,'complete':complete});result['passed'] &= passed
        (DEST/'result.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');assert result['passed'],result
        print(json.dumps(result),flush=True)
    finally:
        for _,_,process,output in jobs:
            if process.poll() is None:process.terminate();process.wait(timeout=5)
            output.close()
if __name__=='__main__':main()
