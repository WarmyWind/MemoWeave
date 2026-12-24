"""Prepare the pinned VAD graph and its Android-specific packaging manifest."""

import hashlib
import json
from pathlib import Path
import re
import shutil


ROOT = Path(__file__).resolve().parents[2]
ANDROID = ROOT / 'apps/android/app'


def copy_verified(source, destination, entry):
    if source.stat().st_size != entry['bytes'] or hashlib.sha256(source.read_bytes()).hexdigest() != entry['sha256']:
        raise ValueError(f'Asset no longer matches its pinned digest: {source.name}')
    shutil.copyfile(source, destination)


def main():
    manifest = json.loads((ROOT / 'specs/models/deployed-candidates/vad.json').read_text(encoding='utf-8'))
    configuration = (ANDROID / 'build.gradle.kts').read_text(encoding='utf-8')
    runtime = re.search(r'implementation\("com\.microsoft\.onnxruntime:onnxruntime-android:([0-9.]+)"\)', configuration)
    if runtime is None:
        raise ValueError('No pinned Android ONNX Runtime dependency')
    adapter = ANDROID / 'src/main/java/memoweave/capture/SileroVad.kt'
    manifest['runtime'] = f'onnxruntime-android-{runtime[1]}-cpu'
    manifest['preprocessing_revision'] = 'android-silero-adapter-sha256:' + hashlib.sha256(adapter.read_bytes()).hexdigest()
    source = ROOT / 'data/models/vad'
    destination = ANDROID / 'src/main/assets/models'
    destination.mkdir(parents=True, exist_ok=True)
    for entry in manifest['files']:
        copy_verified(source / entry['path'], destination / entry['path'], entry)
    for entry in manifest['license']['notice_files']:
        name = 'SILERO_LICENSE.txt' if entry['path'] == 'PUBLISHER_LICENSE.txt' else entry['path']
        copy_verified(source / entry['path'], destination / name, entry)
        entry['path'] = name
    (destination / 'manifest.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'model': 'silero_vad', 'runtime': manifest['runtime'], 'model_bytes': sum(entry['bytes'] for entry in manifest['files'])}))


if __name__ == '__main__':
    main()
