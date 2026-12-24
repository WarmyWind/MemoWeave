"""Install a separate local tokenization manifest; no duplicate model weight bytes."""
from pathlib import Path
import hashlib,json,os
ROOT=Path(__file__).resolve().parents[2]
def sha(path):
    h=hashlib.sha256()
    with path.open('rb') as f:
        while block:=f.read(8<<20):h.update(block)
    return h.hexdigest()
def main():
    source=ROOT/'data/models/understanding';dest=ROOT/'data/models/token_meter';dest.mkdir(parents=True,exist_ok=True)
    model=json.loads((source/'manifest.json').read_text(encoding='utf8'))
    for item in model['files']+model['license']['notice_files']:
        original=source/item['path'];target=dest/item['path'];target.parent.mkdir(parents=True,exist_ok=True)
        assert original.stat().st_size==item['bytes'] and sha(original)==item['sha256']
        if not target.exists():os.link(original,target)
        assert target.stat().st_size==item['bytes'] and sha(target)==item['sha256']
    runtime=ROOT/'.tools/llama/llama-tokenize.exe';broker=ROOT/'workers/inference/host/tokenizer_broker.py';winbox=broker.with_name('winbox.py')
    model.update(name='token_meter',runtime='llama-tokenize-b12320-local-vocabulary-only',conversion_revision='original-gguf-vocabulary-no-model-generation',preprocessing_revision=hashlib.sha256((sha(runtime)+sha(broker)+sha(winbox)+':stdin:ids:no-bos:no-special:no-escape:v1').encode()).hexdigest(),tokenizer_revision='qwen3-gguf-raw-no-bos-no-parse-special-v1',max_input_tokens=24576)
    (dest/'manifest.json').write_text(json.dumps(model,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps({'operator':'local_token_meter','model_weights':'hardlinked_verified_bytes','remote_calls':0,'preprocessing':model['preprocessing_revision']}))
if __name__=='__main__':main()
