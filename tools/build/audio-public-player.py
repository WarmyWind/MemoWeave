"""Local audible public-fixture playback in an isolated process for process-loopback tests."""
from pathlib import Path
import argparse,hashlib,json,os,time,winsound
ROOT=Path(__file__).resolve().parents[2]
def main():
    parser=argparse.ArgumentParser();parser.add_argument('--ready',type=Path,required=True);parser.add_argument('--seconds',type=float,default=660);args=parser.parse_args();assert 1<=args.seconds<=7500
    selection=json.loads((ROOT/'artifacts/speech/asr-selection.json').read_text(encoding='utf8'));sample=selection['samples'][-4];source=ROOT/sample['audio_path'];assert hashlib.sha256(source.read_bytes()).hexdigest()==sample['audio_sha256']
    args.ready.write_text(json.dumps({'pid':os.getpid(),'source_id':sample['id'],'source_sha256':sample['audio_sha256'],'public_fixture':True})+'\n',encoding='utf8')
    try:
        winsound.PlaySound(str(source),winsound.SND_FILENAME|winsound.SND_LOOP|winsound.SND_ASYNC|winsound.SND_NODEFAULT)
        until=time.monotonic()+args.seconds
        while time.monotonic()<until:time.sleep(min(.5,until-time.monotonic()))
    finally:winsound.PlaySound(None,0)
if __name__=='__main__':main()
