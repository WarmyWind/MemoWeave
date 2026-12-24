"""Kill and restart only the MemoWeave QA app process at two actual pipeline boundaries."""
from pathlib import Path
import subprocess,json
ROOT=Path(__file__).resolve().parents[2];ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
rows=[]
for stage in ['encoding','before_manifest_commit']:
    def run(cls,*extras):
        return subprocess.run([str(ADB),'-s','emulator-5556','shell','am','instrument','-w','-r','-e','class',cls,*extras,'org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner'],capture_output=True,timeout=60).stdout.decode('utf8',errors='replace')
    crashed=run('memoweave.CacheCrashTest','-e','fault-stage',stage)
    assert 'Process crashed' in crashed or 'Process crash' in crashed,'Expected controlled app process death did not occur'
    recovered=run('memoweave.CacheCrashRecoveryTest');assert 'OK (1 test)' in recovered and 'actual_process_killed=true' in recovered,recovered
    (ROOT/f'.local/android-cache-crash-{stage}.log').write_text(crashed+'\n'+recovered,encoding='utf8')
    rows.append({'stage':stage,'actual_process_death':True,'uncommitted_acknowledged':False})
print(json.dumps(rows))
