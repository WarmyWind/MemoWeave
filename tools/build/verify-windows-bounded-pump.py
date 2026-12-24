from pathlib import Path
import json,subprocess,sys,time,uuid,shutil,hashlib
ROOT=Path(__file__).resolve().parents[2]
folder=ROOT/'.local'/('bounded-pump-'+str(uuid.uuid4()));folder.mkdir()
binary=folder/'bounded-pump.exe';shutil.copyfile(ROOT/'target/debug/examples/bounded-pump.exe',binary)
(folder/'input-trace.json').write_text(json.dumps({'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'sources':{p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'crates/capture-audio-windows').rglob('*.rs')},'blocked_seconds':60,'capture_seconds':80},indent=2)+'\n',encoding='utf8')
player=subprocess.Popen([sys._base_executable,str(ROOT/'tools/build/audio-public-player.py'),'--ready',str(folder/'player.json'),'--seconds','110'],creationflags=subprocess.CREATE_NO_WINDOW,cwd=ROOT)
try:
    deadline=time.monotonic()+10
    while not (folder/'player.json').exists() and time.monotonic()<deadline:time.sleep(.05)
    public=json.loads((folder/'player.json').read_text(encoding='utf8'));assert public['public_fixture']
    with (folder/'probe.log').open('wb') as log:
        result=subprocess.run([str(binary),str(public['pid']),str(folder)],stdout=log,stderr=subprocess.STDOUT,timeout=150,cwd=ROOT)
    assert result.returncode==0,{'folder':str(folder),'exit':result.returncode}
    import soundfile as sf
    data,rate=sf.read(folder/'first-native.wav',always_2d=True);assert rate==44100 and data.shape[1]==2 and abs(data).max()>.001
    decoded={'independent_decoder':'libsndfile via soundfile','native_rate':rate,'channels':data.shape[1],'frames':len(data),'max_abs':float(abs(data).max())}
    (folder/'independent-wav-decode.json').write_text(json.dumps(decoded,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'folder':str(folder),'passed':True,'independent_decode':decoded}))
finally:
    if player.poll() is None:player.terminate();player.wait(timeout=5)
