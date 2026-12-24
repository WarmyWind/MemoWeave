"""Real Mandarin corpus quality/throughput baseline, with per-sample timing and error evidence."""
from datetime import datetime,timezone
import io
import json
from pathlib import Path
import sys
import time
import unicodedata
import numpy as np
import psutil
import pyarrow.parquet as pq
import soundfile as sf
import sherpa_onnx

ROOT=Path(__file__).resolve().parents[2]
def normalized(text):
    return ''.join(c.lower() for c in unicodedata.normalize('NFKC',text) if unicodedata.category(c)[0] in ('L','N'))
def distance(a,b):
    previous=list(range(len(b)+1))
    for i,x in enumerate(a,1):
        current=[i]
        for j,y in enumerate(b,1):current.append(min(current[-1]+1,previous[j]+1,previous[j-1]+(x!=y)))
        previous=current
    return previous[-1]

def main():
    import argparse
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--limit',type=int,default=409);parser.add_argument('--threads',type=int,default=4);args=parser.parse_args()
    path=ROOT/'data/public/raw/fleurs/parquet-data/cmn_hans_cn/validation-00000-of-00001.parquet'
    base=ROOT/'data/models/asr';process=psutil.Process()
    started=time.perf_counter();cpu_before=process.cpu_times()
    recognizer=sherpa_onnx.OfflineRecognizer.from_sense_voice(model=str(base/'model.int8.onnx'),tokens=str(base/'tokens.txt'),num_threads=args.threads,provider='cpu',language='zh',use_itn=False)
    load=time.perf_counter()-started
    rows=[];maxrss=process.memory_info().rss
    for batch in pq.ParquetFile(path).iter_batches(batch_size=16):
        for sample in batch.to_pylist():
            if len(rows)>=args.limit:break
            audio,sr=sf.read(io.BytesIO(sample['audio']['bytes']),dtype='float32',always_2d=True)
            audio=audio.mean(axis=1);assert sr==16000
            begin=time.perf_counter();stream=recognizer.create_stream();stream.accept_waveform(sr,audio);recognizer.decode_stream(stream);duration=time.perf_counter()-begin
            truth=normalized(sample['raw_transcription']);hyp=normalized(stream.result.text)
            row={'id':sample['id'],'audio_path':sample['audio']['path'],'seconds':len(audio)/sr,'processing_seconds':duration,'rtf':duration/(len(audio)/sr),'truth':sample['raw_transcription'],'hypothesis':stream.result.text,'character_errors':distance(truth,hyp),'reference_characters':len(truth),'language':sample['language']}
            rows.append(row);maxrss=max(maxrss,process.memory_info().rss)
            if len(rows)%50==0:print(json.dumps({'processed':len(rows)}),flush=True)
        if len(rows)>=args.limit:break
    cpu_after=process.cpu_times()
    report={'at':datetime.now(timezone.utc).isoformat(),'fixture':'google/fleurs cmn_hans_cn validation; see fleurs.lock.json','source_sha256':json.loads((ROOT/'evals/fixtures/public/fleurs.lock.json').read_text(encoding='utf8'))['sha256'],'model_manifest':json.loads((base/'manifest.json').read_text(encoding='utf8')),'threads':args.threads,'provider':'cpu','use_itn':False,'normalization':'NFKC, lowercase, retain Unicode letters/numbers; no semantic or numeric equivalence repair','model_load_seconds':load,'samples':len(rows),'audio_seconds':sum(r['seconds'] for r in rows),'processing_seconds':sum(r['processing_seconds'] for r in rows),'duration_seconds':time.perf_counter()-started,'cpu_seconds':cpu_after.user+cpu_after.system-cpu_before.user-cpu_before.system,'peak_sampled_rss_bytes':maxrss,'latency_p50_seconds':float(np.percentile([r['processing_seconds'] for r in rows],50)),'latency_p95_seconds':float(np.percentile([r['processing_seconds'] for r in rows],95)),'rtf_p50':float(np.percentile([r['rtf'] for r in rows],50)),'rtf_p95':float(np.percentile([r['rtf'] for r in rows],95)),'corpus_cer':sum(r['character_errors'] for r in rows)/max(1,sum(r['reference_characters'] for r in rows)),'concurrency_note':'Development environment may include idle emulator and native build; inspect resource traces before freezing production limits. Dataset/model training overlap is unknown.','rows':rows}
    dest=ROOT/'artifacts/performance';dest.mkdir(parents=True,exist_ok=True)
    (dest/'asr-fleurs.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({k:report[k] for k in ['samples','audio_seconds','processing_seconds','rtf_p95','corpus_cer','peak_sampled_rss_bytes']}))

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8');main()
