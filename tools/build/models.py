"""Download explicitly selected, pinned local inference assets. No remote inference calls."""
from __future__ import annotations
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import sys
import urllib.request
import zipfile

import truststore
truststore.inject_into_ssl()
os.environ['HF_HUB_DISABLE_TELEMETRY'] = '1'
os.environ['HF_HUB_DISABLE_XET'] = '1'
from huggingface_hub import snapshot_download

ROOT = Path(__file__).resolve().parents[2]
MODELS = {
    'asr': ('csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17', '2365baeacb507f821a0c8120fcee3d484dba7a07', ['LICENSE', 'README.md', 'model.int8.onnx', 'tokens.txt', 'test_wavs/*.wav']),
    'embedding': ('BAAI/bge-small-zh-v1.5', '7999e1d3359715c523056ef9478215996d62a620', ['LICENSE', 'README.md', '*.json', 'vocab.txt', 'model.safetensors']),
    'understanding': ('Qwen/Qwen3-4B-GGUF', 'bc640142c66e1fdd12af0bd68f40445458f3869b', ['LICENSE', 'README.md', 'params', 'Qwen3-4B-Q4_K_M.gguf']),
}
LLAMA_ASSETS = {
    'llama-b12320-bin-win-cuda-12.4-x64.zip': 'd58cded0abebfff8b50a5a480dccb61b046bcf9a40e67e12970d1b277df7c5b5',
    'cudart-llama-bin-win-cuda-12.4-x64.zip': '8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6',
}

def sha256(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(8 << 20), b''): h.update(block)
    return h.hexdigest()

def model(name):
    repo, revision, patterns = MODELS[name]
    dest = ROOT / 'data/models' / name
    snapshot_download(repo_id=repo, revision=revision, allow_patterns=patterns, local_dir=dest, token=False, max_workers=2)
    files = [{'path': str(p.relative_to(dest)).replace('\\', '/'), 'bytes': p.stat().st_size, 'sha256': sha256(p)} for p in sorted(dest.rglob('*')) if p.is_file() and '.cache' not in p.parts and p.name != 'manifest.json']
    manifest = {'schema_version': 1, 'capability': name, 'repo': repo, 'revision': revision, 'source_url': f'https://huggingface.co/{repo}/tree/{revision}', 'downloaded_at': datetime.now(timezone.utc).isoformat(), 'state': 'downloaded_pending_validation', 'files': files, 'execution': 'local_only', 'trust_remote_code': False}
    # Acquisition never overwrites an approved C-MDL manifest/preprocessing identity.
    (dest / 'download.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps({'downloaded': name, 'files': len(files), 'bytes': sum(f['bytes'] for f in files)}), flush=True)

def llama():
    dest = ROOT / '.tools/llama'; dest.mkdir(parents=True, exist_ok=True)
    cache = ROOT / '.tools/downloads'
    for name, expected in LLAMA_ASSETS.items():
        path = cache / name
        if not path.exists() or sha256(path) != expected:
            temp = path.with_suffix('.partial')
            with urllib.request.urlopen('https://github.com/ggml-org/llama.cpp/releases/download/b12320/' + name, timeout=120) as res, temp.open('wb') as out:
                while block := res.read(8 << 20): out.write(block)
            if sha256(temp) != expected: raise RuntimeError('llama.cpp payload checksum mismatch: ' + name)
            temp.replace(path)
        with zipfile.ZipFile(path) as z:
            for entry in z.infolist():
                target = (dest / entry.filename).resolve()
                if not target.is_relative_to(dest.resolve()): raise RuntimeError('Unsafe zip path')
            z.extractall(dest)
    print(json.dumps({'downloaded': 'llama.cpp', 'revision': 'b12320'}), flush=True)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('assets', nargs='+', choices=[*MODELS, 'llama'])
    args = p.parse_args()
    with ThreadPoolExecutor(max_workers=3) as pool:
        futures = [pool.submit(llama if name == 'llama' else model, *([] if name == 'llama' else [name])) for name in args.assets]
        for future in futures: future.result()

if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf8')
    main()
