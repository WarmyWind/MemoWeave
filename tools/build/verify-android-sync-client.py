"""Real Android client/TLS/codec/cache against an explicitly authored protocol endpoint."""
from pathlib import Path
import importlib.util,json,subprocess,tempfile,time
ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('build_environment',ROOT/'tools/build/run.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
def main():
    env=module.environment();adb=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
    with tempfile.TemporaryDirectory(prefix='android-sync-',dir=ROOT/'.local') as folder:
        directory=Path(folder)
        with (ROOT/'.local/android-sync-contract-server.log').open('w',encoding='utf8') as output:
            server=subprocess.Popen([str(ROOT/'target/debug/examples/phone-sync-contract.exe'),folder],cwd=ROOT,env=env,stdout=output,stderr=subprocess.STDOUT)
            try:
                deadline=time.monotonic()+5
                while not (directory/'qr.json').exists() and time.monotonic()<deadline:time.sleep(.025)
                subprocess.run([str(adb),'-s','emulator-5556','shell','-T','run-as','org.memoweave.app','tee','files/native-sync-test.json'],input=(directory/'qr.json').read_bytes(),stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,check=True,timeout=10)
                result=subprocess.run([str(adb),'-s','emulator-5556','shell','am','instrument','-w','-r','-e','class','memoweave.NativeSyncTest','org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner'],capture_output=True,timeout=90)
                text=result.stdout.decode('utf8',errors='replace');(ROOT/'.local/android-sync-contract-client.log').write_text(text,encoding='utf8')
                assert 'OK (1 test)' in text and 'AND_NATIVE_CLIENT actual_tls=true' in text,'Android client failed; inspect local client log'
                assert server.wait(timeout=10)==0,'Contract endpoint failed; inspect local server log'
            finally:
                if server.poll() is None:server.terminate();server.wait(timeout=5)
                (directory/'qr.json').unlink(missing_ok=True)
    print(json.dumps({'android_client_actual':True,'tls_actual':True,'primary_ack_fixture':True,'primary_durability_claim':False}))
if __name__=='__main__':main()
