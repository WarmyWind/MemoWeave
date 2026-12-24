"""Play fixed public test audio on the phone browser over the authorized LAN.

Only two public fixture routes are served. No arbitrary files or directories.
The actual PC test opens its microphone only after the browser's playing event.
"""
from pathlib import Path
import argparse,hashlib,http.server,json,re,subprocess,threading,time,xml.etree.ElementTree as ET
import numpy as np
import soundfile as sf
ROOT=Path(__file__).resolve().parents[2]
ADB=ROOT/'.tools/android-sdk/platform-tools/adb.exe'
OUT=ROOT/'.local/physical-microphone'
def main():
    p=argparse.ArgumentParser();p.add_argument('--serial',required=True);p.add_argument('--host',required=True);a=p.parse_args()
    OUT.mkdir(parents=True,exist_ok=True)
    for name in ['ready.json','playing.json','ended.json','state.json']:(OUT/name).unlink(missing_ok=True)
    source=json.loads((ROOT/'artifacts/speech/asr-selection.json').read_text(encoding='utf8'))['samples'][:10]
    audio=[np.zeros(3*16000,dtype=np.int16)];manifest=[]
    for s in source:
        f=ROOT/s['audio_path'];assert hashlib.sha256(f.read_bytes()).hexdigest()==s['audio_sha256']
        pcm,rate=sf.read(f,dtype='int16');assert rate==16000 and pcm.ndim==1
        audio.extend([pcm,np.zeros(8000,dtype=np.int16)])
        manifest.append({'id':s['id'],'sha256':s['audio_sha256'],'samples':len(pcm)})
    sf.write(OUT/'public.wav',np.concatenate(audio),16000,subtype='PCM_16')
    wave=(OUT/'public.wav').read_bytes()
    html='''<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>织记物理音频测试</title><style>body{font:22px sans-serif;padding:35px;color:#23364d}button{font-size:24px;padding:28px;background:#2f5278;color:white;border:0;border-radius:12px}</style><h1>织记物理音频测试</h1><p>固定公开语音，只在本次测试播放。</p><button onclick="a.play();this.textContent='正在播放公开测试音频'">播放公开测试音频</button><audio id="a" src="/public.wav"></audio><script>a.onplaying=()=>fetch('/started');a.onended=()=>fetch('/ended');</script></html>'''.encode('utf8')
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self,*args):pass
        def do_GET(self):
            path=self.path.split('?')[0]
            if path=='/':body=html;mime='text/html; charset=utf-8'
            elif path=='/public.wav':body=wave;mime='audio/wav'
            elif path in ['/started','/ended']:
                key='playing.json' if path=='/started' else 'ended.json'
                (OUT/key).write_text(json.dumps({'actual_browser_event':True,'time_ns':time.time_ns()}),encoding='utf8');body=b'ok';mime='text/plain'
            else:self.send_error(404);return
            self.send_response(200);self.send_header('Content-Type',mime);self.send_header('Content-Length',str(len(body)));self.send_header('Cache-Control','no-store');self.end_headers()
            try:self.wfile.write(body)
            except (BrokenPipeError,ConnectionResetError):pass
    server=http.server.ThreadingHTTPServer((a.host,19390),Handler)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    child=None
    def adb(*args):return subprocess.run([str(ADB),'-s',a.serial,*args],capture_output=True,check=True,timeout=30).stdout
    try:
        binaries=list((ROOT/'target/debug/deps').glob('physical_microphone-*.exe'));assert binaries
        binary=max(binaries,key=lambda f:f.stat().st_mtime)
        import os
        env=os.environ.copy();env['MEMOWEAVE_PHYSICAL_MIC']='1';env['MEMOWEAVE_BASE_PYTHON']='C:/Users/Administrator/AppData/Roaming/uv/python/cpython-3.11.11-windows-x86_64-none/python.exe'
        with (OUT/'pc-test.log').open('w',encoding='utf8') as log:
            child=subprocess.Popen([str(binary),'--ignored','--exact','actual_connected_microphone_with_public_phone_speaker','--nocapture'],cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT)
            deadline=time.monotonic()+90
            while not (OUT/'ready.json').exists():
                assert child.poll() is None,'PC test exited before microphone readiness'
                assert time.monotonic()<deadline;time.sleep(.1)
            adb('shell','am','start','-W','-a','android.intent.action.VIEW','-d',f'http://{a.host}:19390/','-n','com.android.chrome/com.google.android.apps.chrome.IntentDispatcher')
            adb('forward','tcp:19392','localabstract:chrome_devtools_remote')
            player=subprocess.run([str(ROOT/'.tools/agent-node/node.exe'),str(ROOT/'evals/modules/WAC/phone-player-cdp.cjs'),f'http://{a.host}:19390/'],cwd=ROOT,capture_output=True,timeout=40)
            (OUT/'phone-player.log').write_bytes(player.stdout+player.stderr)
            assert player.returncode==0,'phone fixture tab not ready; no microphone should be opened'
            assert child.wait(timeout=85)==0,'physical microphone test failed; inspect own local diagnostics'
        (OUT/'playback.json').write_text(json.dumps({'public_inputs':manifest,'wave_sha256':hashlib.sha256(wave).hexdigest(),'wave_seconds':len(np.concatenate(audio))/16000,'physical_phone_browser':True,'playing_event':(OUT/'playing.json').exists(),'ended_event':(OUT/'ended.json').exists(),'not_pcm_injection':True},indent=2)+'\n',encoding='utf8')
        print(json.dumps({'actual_phone_public_playback':True,'pc_test_passed':True}))
    finally:
        subprocess.run([str(ROOT/'.tools/agent-node/node.exe'),str(ROOT/'evals/modules/WAC/phone-player-cdp.cjs'),f'http://{a.host}:19390/','stop'],cwd=ROOT,capture_output=True,timeout=15)
        server.shutdown();server.server_close()
        subprocess.run([str(ADB),'-s',a.serial,'forward','--remove','tcp:19392'],capture_output=True,timeout=10)
        if child and child.poll() is None:child.terminate();child.wait(timeout=5)
if __name__=='__main__':main()
