"""Actual public clip playback plus explicit silence; a second isolated player enables scoped route switches."""
from io import BytesIO
from pathlib import Path
import argparse,hashlib,json,os,time,winsound
ROOT=Path(__file__).resolve().parents[2]
parser=argparse.ArgumentParser();parser.add_argument('--folder',type=Path,required=True);parser.add_argument('--slot',type=int,required=True);parser.add_argument('--phase',type=int,required=True);parser.add_argument('--start',type=float,required=True);parser.add_argument('--seconds',type=int,required=True)
parser.add_argument('--work-manifest', type=Path)
args=parser.parse_args()


def render_work_clip(entry):
    import numpy as np
    import soundfile

    source = Path(entry['path']).resolve(strict=True)
    assert source.is_relative_to(ROOT/'.local') or source.is_relative_to(ROOT/'data/public')
    original = source.read_bytes()
    assert hashlib.sha256(original).hexdigest() == entry['sha256']
    # Use the same fixed playback level as the native speech loopback fixture.
    pcm, rate = soundfile.read(BytesIO(original), dtype='float32')
    assert rate == 16000 and pcm.ndim == 1 and np.isfinite(pcm).all()
    assert abs(len(pcm) / rate - entry['audio_seconds']) < 0.001
    replay = BytesIO()
    soundfile.write(replay, pcm * 0.08, rate, format='WAV', subtype='PCM_16')
    media = replay.getvalue()
    return {'id': entry['id'], 'kind': entry['kind'], 'sha256': entry['sha256'],
            'playback_sha256': hashlib.sha256(media).hexdigest()}, media


if args.work_manifest:
    selection = json.loads(args.work_manifest.read_text(encoding='utf8'))
    public = selection['public']
    authored = selection['authored']
    assert len(public) >= len(authored) and authored
    ordered = [clip for pair in zip(authored, public) for clip in pair] + public[len(authored):]
    clips = [render_work_clip(entry) for entry in ordered]
    method = winsound.SND_MEMORY
else:
    selection = json.loads((ROOT/'artifacts/speech/asr-selection.json').read_text(encoding='utf8'))
    samples = selection['samples']
    chosen = [samples[i] for i in [0,7,13,25,38,49,61,73,84,97,100,103] if i < len(samples)]
    clips = []
    for sample in chosen:
        source = ROOT/sample['audio_path']
        assert hashlib.sha256(source.read_bytes()).hexdigest() == sample['audio_sha256']
        clips.append(({'id': sample['id'], 'sha256': sample['audio_sha256']}, str(source)))
    method = winsound.SND_FILENAME

(args.folder/f'player-{args.slot}.json').write_text(json.dumps({'pid':os.getpid(),'slot':args.slot,'public_fixture':True,'sources':[entry for entry, _ in clips]})+'\n',encoding='utf8')
try:
    with (args.folder/f'player-{args.slot}-timeline.jsonl').open('w',encoding='utf8',buffering=1) as log:
        index=0
        while time.time()<args.start+args.seconds:
            elapsed=time.time()-args.start
            if elapsed<0 or int(max(0,elapsed)//args.phase)%2!=args.slot or int(elapsed)%60>=48:
                time.sleep(.1);continue
            sample, media = clips[index % len(clips)]
            index += 1
            log.write(json.dumps({'kind':'play_start','utc_seconds':time.time(),'id':sample['id'],'sha256':sample['sha256'],'simulation':'public work script, not natural work or original occurrence'})+'\n')
            # Python 3.11: synchronous playback is the default (SND_SYNC is only exposed by newer Python).
            winsound.PlaySound(media, method | winsound.SND_NODEFAULT)
            log.write(json.dumps({'kind':'play_end','utc_seconds':time.time(),'id':sample['id']})+'\n');time.sleep(.5)
finally:winsound.PlaySound(None,0)
