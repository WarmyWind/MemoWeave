"""Package bounded public PCM fixtures for emulator tests; source locks remain authoritative."""
from pathlib import Path
import hashlib,json
import numpy as np
import onnxruntime as ort
import soundfile as sf
ROOT=Path(__file__).resolve().parents[2]
selection=json.loads((ROOT/'artifacts/speech/asr-selection.json').read_text(encoding='utf8'))
selected=selection['samples'][:4]+selection['samples'][-4:]
dest=ROOT/'apps/android/app/src/androidTest/assets/public';dest.mkdir(parents=True,exist_ok=True)
options=ort.SessionOptions();options.intra_op_num_threads=1;options.inter_op_num_threads=1
vad=ort.InferenceSession(str(ROOT/'data/models/vad/silero_vad.onnx'),sess_options=options,providers=['CPUExecutionProvider'])
rows=[]
for index,sample in enumerate(selected):
    path=ROOT/sample['audio_path'];assert hashlib.sha256(path.read_bytes()).hexdigest()==sample['audio_sha256']
    audio,sr=sf.read(path,dtype='int16');assert sr==16000 and audio.ndim==1
    audio=audio[:16000*20]
    cases=[(f'public-{index:02}',audio)]
    if index==0:
        cases += [('silence',np.zeros(32000,dtype=np.int16)),('short',audio[:2400]),('long-with-pauses',np.concatenate([np.concatenate([audio,np.zeros(16000,dtype=np.int16)]) for _ in range(4)])),('quiet-gain',(audio.astype(np.float32)*.1).astype(np.int16))]
    for name,pcm in cases:
        raw=pcm.astype('<i2').tobytes();(dest/(name+'.pcm')).write_bytes(raw)
        hidden=np.zeros((2,1,64),np.float32);cell=hidden.copy();probabilities=[]
        for start in range(0,len(pcm),512):
            x=np.zeros((1,512),np.float32);chunk=pcm[start:start+512];x[0,:len(chunk)]=chunk/32768.
            probability,hidden,cell=vad.run(None,{'x':x,'h':hidden,'c':cell});probabilities.append(float(probability[0,0]))
        rows.append({'name':name,'source_id':sample['id'],'source_sha256':sample['audio_sha256'],'pcm_sha256':hashlib.sha256(raw).hexdigest(),'samples':len(pcm),'probabilities':probabilities,'controlled_variant':not name.startswith('public-')})
(dest/'manifest.json').write_text(json.dumps(rows,ensure_ascii=False,separators=(',',':'))+'\n',encoding='utf8')
summary={'cases':len(rows),'public_recordings':len(selected),'controlled_variants':4,'audio_seconds':sum(r['samples'] for r in rows)/16000,'scope':'Public AISHELL/FLEURS recordings and explicitly controlled variants; dates remain unknown; emulator replay is synthetic.'}
(ROOT/'.local/android-fixture-summary.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8');print(json.dumps(summary))
