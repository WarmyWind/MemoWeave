"""Snapshot primary publisher notices and prepare explicit, locally verifiable model manifests."""
from pathlib import Path
import hashlib
import importlib.metadata
import json
import shutil
import urllib.request
import truststore
truststore.inject_into_ssl()
ROOT=Path(__file__).resolve().parents[2]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def row(p,base):return {'path':p.relative_to(base).as_posix(),'sha256':sha(p),'bytes':p.stat().st_size}
def fetch(url,path):
    path.parent.mkdir(parents=True,exist_ok=True)
    with urllib.request.urlopen(url,timeout=90) as response:data=response.read()
    path.write_bytes(data)
    return sha(path)

licenses={
 'asr':('LicenseRef-FunASR-1.1','https://github.com/modelscope/FunASR/blob/0cdf87def7b7e87a29b2b7ff057dd7c6a402ed84/MODEL_LICENSE','FunAudioLLM / Alibaba; SenseVoiceSmall; k2-fsa sherpa-onnx conversion','https://raw.githubusercontent.com/modelscope/FunASR/0cdf87def7b7e87a29b2b7ff057dd7c6a402ed84/MODEL_LICENSE'),
 'speaker':('Apache-2.0','https://modelscope.cn/api/v1/models/iic/speech_campplus_sv_zh-cn_16k-common','Alibaba 3D-Speaker / CAM++; k2-fsa conversion','https://raw.githubusercontent.com/modelscope/3D-Speaker/main/LICENSE'),
 'vad':('MIT','https://github.com/snakers4/silero-vad/blob/master/LICENSE','Silero Team; k2-fsa ONNX conversion','https://raw.githubusercontent.com/snakers4/silero-vad/master/LICENSE'),
 'embedding':('MIT','https://huggingface.co/BAAI/bge-small-zh-v1.5','Beijing Academy of Artificial Intelligence; BGE small zh v1.5','https://raw.githubusercontent.com/FlagOpen/FlagEmbedding/master/LICENSE'),
 'ocr':('Apache-2.0','https://github.com/RapidAI/RapidOCR','PaddleOCR / RapidAI; PP-OCRv4 and mobile direction classifier','https://raw.githubusercontent.com/RapidAI/RapidOCR/main/LICENSE'),
 'understanding':('Apache-2.0','https://huggingface.co/Qwen/Qwen3-4B-GGUF','Qwen Team; Qwen3-4B GGUF Q4_K_M',None),
}

# Copy the already installed, actually tested wheel assets so runtime does not silently choose a new model.
import rapidocr_onnxruntime
ocr=ROOT/'data/models/ocr';ocr.mkdir(parents=True,exist_ok=True)
package=Path(rapidocr_onnxruntime.__file__).parent
for p in (package/'models').glob('*.onnx'):shutil.copyfile(p,ocr/p.name)

for name,(identifier,source,attribution,url) in licenses.items():
    base=ROOT/'data/models'/name
    oldpath=base/'manifest.json'
    old=json.loads(oldpath.read_text(encoding='utf8')) if oldpath.exists() else json.loads((base/'download.json').read_text(encoding='utf8')) if (base/'download.json').exists() else {}
    if old and old.get('name')==name and old.get('schema_version')==1:continue
    notice=base/'PUBLISHER_LICENSE.txt'
    if url:fetch(url,notice)
    else:shutil.copyfile(base/'LICENSE',notice)
    if name=='speaker':
        fetch(source,base/'publisher-model-metadata.json')
        info=json.loads((base/'publisher-model-metadata.json').read_text(encoding='utf8'))
        assert info['Data']['License']=='Apache License 2.0'
    files=sorted(p for p in base.rglob('*') if p.is_file() and '.cache' not in p.parts and p.suffix not in ('.wav',) and p.name not in ('manifest.json','download.json','PUBLISHER_LICENSE.txt','publisher-model-metadata.json','conversion.json') and not p.name.lower().startswith(('readme','license')))
    capability={'understanding':'structured_generation'}.get(name,name)
    weights=[p for p in files if p.suffix in ('.onnx','.gguf','.safetensors')]
    if not weights:raise RuntimeError('No actual weights: '+name)
    revision=old.get('revision') or 'published-artifact-sha256:'+sha(weights[0])
    conversion='publisher-graph-artifact-sha256:'+sha(weights[0])
    if name=='embedding':
        if not (base/'encoder.onnx').exists():raise RuntimeError('Run export-embedding.py first')
        conversion='controlled-export-script-sha256:'+sha(ROOT/'tools/build/export-embedding.py')
    if name=='ocr':revision='rapidocr-onnxruntime-wheel:'+importlib.metadata.version('rapidocr-onnxruntime')
    manifest={'schema_version':1,'name':name,'capability':capability,'source_url':old.get('source_url') or old.get('url') or source,'revision':revision,'files':[row(p,base) for p in files],'license':{'identifier':identifier,'source_url':source,'attribution':attribution,'notice_files':[row(notice,base)]+([row(base/'publisher-model-metadata.json',base)] if name=='speaker' else [])},'runtime':'llama.cpp-b12320' if name=='understanding' else 'onnxruntime-cpu' if name in ('embedding','ocr') else 'sherpa-onnx-2.0.1-cpu','conversion_revision':conversion,'preprocessing_revision':{'asr':'mono-f32-16k-itn-off-v1','speaker':'fbank80-global-mean-16k-v1','vad':'silero-v4-512-window-16k-v1','ocr':'rapidocr-v1.4.4-default-v1','embedding':'bge-cls-l2-query-prefix-v1','understanding':'qwen3-gguf-template-reasoning-off-v1'}[name],'tokenizer_revision':revision if name in ('embedding','understanding') else None,'sample_rate':16000 if name in ('asr','speaker','vad') else None,'output_dimension':512 if name=='embedding' else 192 if name=='speaker' else None,'max_input_tokens':512 if name=='embedding' else 4096 if name=='understanding' else None,'local_only':True}
    oldpath.write_text(json.dumps(manifest,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'prepared':name,'files':len(files),'license':identifier}),flush=True)
