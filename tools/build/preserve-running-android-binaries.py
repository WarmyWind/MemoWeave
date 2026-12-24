"""Read back installed frozen APKs without stopping, updating or instrumenting the devices."""
from pathlib import Path
import hashlib,json,subprocess
ROOT=Path(__file__).resolve().parents[2];dest=ROOT/'.local/android-8h-matrix';control=json.loads((dest/'control.json').read_text());adb=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
names=[('org.memoweave.app','apps/android/app/build/outputs/apk/debug/app-debug.apk','frozen-app.apk'),('org.memoweave.app.test','apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk','frozen-test.apk')]
rows=[]
for package,key,leaf in names:
    path=subprocess.run([str(adb),'-s','emulator-5554','shell','pm','path',package],check=True,capture_output=True,text=True).stdout.strip();assert path.startswith('package:/data/app/') and path.endswith('/base.apk') and '\n' not in path
    out=dest/leaf;subprocess.run([str(adb),'-s','emulator-5554','pull',path.removeprefix('package:'),str(out)],check=True,capture_output=True);sha=hashlib.sha256(out.read_bytes()).hexdigest();assert sha==control['apk_sha256'][key];rows.append({'package':package,'installed_apk_sha256':sha,'matches_original_run_pin':True,'path':out.relative_to(ROOT).as_posix()})
(dest/'frozen-installed-binaries.json').write_text(json.dumps(rows,indent=2)+'\n',encoding='utf8');print(json.dumps({'installed_binaries_preserved':True,'capture_or_instrumentation_changed':False}))
