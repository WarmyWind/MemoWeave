"""Actual Android client against production primary protocol and SQLCipher/ING/Blob durability."""
from pathlib import Path
import argparse,importlib.util,json,subprocess,tempfile,time
ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('build_environment',ROOT/'tools/build/run.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial',default='emulator-5556')
    args=parser.parse_args()
    env=module.environment();adb=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
    device=[str(adb),'-s',args.serial]
    emulator=subprocess.check_output([*device,'shell','getprop','ro.kernel.qemu'],timeout=10)
    if emulator.strip()!=b'1':
        raise SystemExit('The test host address is specific to the Android SDK emulator.')
    with tempfile.TemporaryDirectory(prefix='android-primary-',dir=ROOT/'.local') as folder:
        directory=Path(folder)
        with (ROOT/'.local/android-primary-server.log').open('w',encoding='utf8') as output:
            server=subprocess.Popen([str(ROOT/'target/debug/examples/android-primary-probe.exe'),folder],cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
            try:
                deadline=time.monotonic()+10
                while not (directory/'qr.json').exists() and time.monotonic()<deadline:time.sleep(.025)
                subprocess.run([*device,'shell','-T','run-as','org.memoweave.app','tee','files/primary-sync-test.json'],input=(directory/'qr.json').read_bytes(),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,check=True,timeout=10)
                result=subprocess.run([*device,'shell','am','instrument','-w','-r','-e','class','memoweave.PrimarySyncTest','org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner'],capture_output=True,timeout=90)
                text=result.stdout.decode('utf8',errors='replace');(ROOT/'.local/android-primary-client.log').write_text(text,encoding='utf8')
                assert 'OK (1 test)' in text and 'SYN_ANDROID_DURABLE actual_android=true' in text,'Inspect local Android primary client log'
                assert server.wait(timeout=10)==0,'Inspect local primary server log'
            finally:
                if server.poll() is None:server.terminate();server.wait(timeout=5)
                (directory/'qr.json').unlink(missing_ok=True)
    print(json.dumps({'android_actual':True,'production_primary_session':True,'sqlcipher_ing_blob_actual':True,'authored_durable_ack':False}))
if __name__=='__main__':main()
