"""Actual Android emulator client to Rust server; QR bytes are copied only into app-private test storage."""
from pathlib import Path
import argparse,importlib.util,json,re,subprocess,tempfile,time
ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('build_environment',ROOT/'tools/build/run.py');module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial',default='emulator-5556')
    parser.add_argument('--probe',type=Path,default=ROOT/'target/debug/examples/pairing-probe.exe')
    parser.add_argument('--output',type=Path,default=ROOT/'.local')
    args=parser.parse_args()
    output=args.output.resolve()
    if not output.is_relative_to((ROOT/'.local').resolve()) or not args.probe.is_file():
        parser.error('Use a project test output directory and a built pairing probe.')
    env=module.environment();adb=ROOT/'.tools/android-sdk/platform-tools/adb.exe';serial=args.serial
    if not re.fullmatch(r'emulator-\d+',serial):
        parser.error('This fixture requires an Android emulator.')
    identity=subprocess.run([str(adb),'-s',serial,'shell','getprop','ro.kernel.qemu'],
        capture_output=True,check=True,timeout=10)
    if identity.stdout.strip()!=b'1':
        parser.error('The selected device did not identify itself as an emulator.')
    output.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='android-tls-',dir=output) as folder:
        directory=Path(folder)
        with (output/'android-tls-server.log').open('w',encoding='utf8') as log:
            server=subprocess.Popen([str(args.probe.resolve()),folder],cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT)
            try:
                deadline=time.monotonic()+5
                while not (directory/'qr.json').exists() and time.monotonic()<deadline:time.sleep(.025)
                qr=(directory/'qr.json').read_bytes()
                subprocess.run([str(adb),'-s',serial,'shell','-T','run-as','org.memoweave.app','tee','files/pairing-test.json'],input=qr,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,check=True,timeout=10)
                result=subprocess.run([str(adb),'-s',serial,'shell','am','instrument','-w','-r','-e','class','memoweave.SyncPairingTest','org.memoweave.app.test/androidx.test.runner.AndroidJUnitRunner'],capture_output=True,timeout=70)
                text=result.stdout.decode('utf8',errors='replace');(output/'android-tls-client.log').write_text(text,encoding='utf8')
                assert 'OK (1 test)' in text and 'AND_TLS actual_android_jsse=true' in text,'Android TLS test failed; see local client log'
                assert server.wait(timeout=10)==0,'Rust TLS test failed; see local server log'
            finally:
                if server.poll() is None:server.terminate();server.wait(timeout=5)
                (directory/'qr.json').unlink(missing_ok=True)
    print(json.dumps({'actual_android_tls13':True,'secrets_logged':False}))
if __name__=='__main__':main()
