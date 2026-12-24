"""Explicit public process playback and muted virtual microphone; no ambient recording retained."""
from pathlib import Path
import argparse,json,subprocess,time,uuid,sys
ROOT=Path(__file__).resolve().parents[2];PROBE=ROOT/'target/debug/audio-probe.exe'
def main():
    parser=argparse.ArgumentParser();parser.add_argument('--seconds',type=float,default=10);args=parser.parse_args();assert 1<=args.seconds<=7200
    directory=ROOT/'.local'/('audio-probe-'+str(uuid.uuid4()));directory.mkdir(parents=True)
    devices=json.loads(subprocess.check_output([str(PROBE),'devices'],cwd=ROOT).decode('utf8'));(directory/'devices.json').write_text(json.dumps(devices,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    subprocess.run([str(PROBE),'gate-negative'],cwd=ROOT,check=True)
    ready=directory/'player.json';player=subprocess.Popen([sys._base_executable,str(ROOT/'tools/build/audio-public-player.py'),'--ready',str(ready),'--seconds',str(args.seconds*3+30)],cwd=ROOT,creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        until=time.monotonic()+10
        while not ready.exists() and time.monotonic()<until:time.sleep(.05)
        identity=json.loads(ready.read_text(encoding='utf8'));time.sleep(.25)
        result=subprocess.run([str(PROBE),'process',str(identity['pid']),str(args.seconds),str(directory/'public-tail.f32')],capture_output=True,timeout=args.seconds+20)
        (directory/'process.log').write_bytes(result.stdout+result.stderr);assert result.returncode==0,{'log':(directory/'process.log').as_posix(),'returncode':result.returncode}
        metrics=json.loads(result.stdout.decode('utf8').splitlines()[-1]);assert metrics['actual_wasapi'] and metrics['frames']>0 and metrics['max_abs']>.001
        virtual=next(e for e in devices if e['capture'] and 'Steam Streaming Microphone' in e['name'])
        microphone=subprocess.run([str(PROBE),'muted-virtual-microphone',virtual['id'],str(args.seconds)],capture_output=True,timeout=args.seconds+20);(directory/'microphone.log').write_bytes(microphone.stdout+microphone.stderr);assert microphone.returncode==0,(directory/'microphone.log').as_posix()
        mic=json.loads(microphone.stdout.decode('utf8').splitlines()[-1]);assert mic['frames']>0 and mic['max_abs']<=.0001
        process_output=(directory/'dual-process.log').open('wb');mic_output=(directory/'dual-microphone.log').open('wb')
        try:
            dual_process=subprocess.Popen([str(PROBE),'process',str(identity['pid']),str(args.seconds)],stdout=process_output,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
            dual_mic=subprocess.Popen([str(PROBE),'muted-virtual-microphone',virtual['id'],str(args.seconds)],stdout=mic_output,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
            assert dual_process.wait(timeout=args.seconds+20)==0;assert dual_mic.wait(timeout=20)==0
        finally:process_output.close();mic_output.close()
        dual=[json.loads((directory/n).read_text(encoding='utf8').splitlines()[-1]) for n in ['dual-process.log','dual-microphone.log']]
        assert all(m['frames']>0 for m in dual);assert dual[0]['max_abs']>.001 and dual[1]['max_abs']<=.0001
        report={'scope':'Actual WASAPI on Windows11; public process audio and separately muted virtual capture endpoint; three configurations including simultaneous tracks; no natural microphone, headphone, protected content or physical route change claim','seconds_per_configuration':args.seconds,'process':metrics,'muted_virtual_microphone':mic,'dual':dual,'public_fixture':identity}
        (directory/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps({'directory':str(directory),'passed':True,'process_frames':metrics['frames'],'muted_mic_frames':mic['frames']}))
    finally:
        if player.poll() is None:player.terminate();player.wait(timeout=5)
if __name__=='__main__':main()
