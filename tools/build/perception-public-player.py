"""Hash-locked meeting/general-speech playlist for joint perception load tests."""
from array import array
from pathlib import Path
import argparse,hashlib,json,os,time,wave,winsound
ROOT=Path(__file__).resolve().parents[2]
p=argparse.ArgumentParser();p.add_argument('--ready',type=Path,required=True);p.add_argument('--seconds',type=int,default=180);p.add_argument('--gain',type=float,default=1.0);args=p.parse_args()
assert 10<=args.seconds<=7500
assert 0 < args.gain <= 1
selection=json.loads((ROOT/'evals/modules/SPC/asr-selection.manifest.json').read_text(encoding='utf8'))
chosen=[selection['samples'][i] for i in [0,1,4,5,10,24,32,56,64,65,72,80,90,100]]
frames=[];sources=[];offset=0
for sample in chosen:
    path=ROOT/sample['audio_path'];assert hashlib.sha256(path.read_bytes()).hexdigest()==sample['audio_sha256']
    with wave.open(str(path),'rb') as reader:
        assert (reader.getnchannels(),reader.getsampwidth(),reader.getframerate())==(1,2,16000)
        raw=reader.readframes(reader.getnframes());assert len(raw)==reader.getnframes()*2
    if args.gain != 1:
        samples = array('h')
        samples.frombytes(raw)
        raw = array('h', (round(value * args.gain) for value in samples)).tobytes()
    sources.append({'id':sample['id'],'sha256':sample['audio_sha256'],'playlist_start_sample':offset,'samples':len(raw)//2});offset+=len(raw)//2;frames.append(raw)
playlist=args.ready.with_suffix('.playlist.wav')
with wave.open(str(playlist),'wb') as writer:
    writer.setnchannels(1);writer.setsampwidth(2);writer.setframerate(16000)
    for raw in frames:writer.writeframes(raw)
pending = args.ready.with_suffix('.pending')
pending.write_text(json.dumps({'pid':os.getpid(),'public_fixture':True,'playlist_sha256':hashlib.sha256(playlist.read_bytes()).hexdigest(),'duration_seconds':offset/16000,'sources':sources,'gain':args.gain,'limit':'Fixed gain concatenation and repetition of public clips for load simulation.'}),encoding='utf8')
pending.replace(args.ready)
try:
    winsound.PlaySound(str(playlist),winsound.SND_FILENAME|winsound.SND_LOOP|winsound.SND_ASYNC|winsound.SND_NODEFAULT)
    until=time.monotonic()+args.seconds
    while time.monotonic()<until:time.sleep(min(.25,until-time.monotonic()))
finally:winsound.PlaySound(None,0)
