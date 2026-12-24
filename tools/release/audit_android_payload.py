"""Audit native libraries, deployment assets and test-fixture separation in APKs."""

import argparse
import hashlib
import json
from pathlib import Path
import zipfile


ROOT = Path(__file__).resolve().parents[2]
CALENDAR = 'assets/calendar/navigation.json'
SYNC_SCHEMA = 'assets/sync/messages.schema.json'
MODEL_DIR = 'assets/models/'
MODEL_MANIFEST = MODEL_DIR + 'manifest.json'
REQUIRED_LIBRARIES = {'libonnxruntime.so', 'libonnxruntime4j_jni.so'}
SUPPORTED_ABIS = {'arm64-v8a', 'armeabi-v7a', 'x86', 'x86_64'}
STARTUP_PROFILES = {'assets/dexopt/baseline.prof', 'assets/dexopt/baseline.profm'}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def entry_record(archive, name):
    with archive.open(name) as content:
        entry_hash = hashlib.file_digest(content, 'sha256').hexdigest()
    return {'path': name, 'sha256': entry_hash, 'bytes': archive.getinfo(name).file_size}


def audit(path, test=False):
    with path.open('rb') as binary:
        apk_hash = hashlib.file_digest(binary, 'sha256').hexdigest()
    with zipfile.ZipFile(path) as archive:
        entries = archive.namelist()
        if len(set(entries)) != len(entries) or archive.testzip() is not None:
            raise ValueError(f'{path.name} has duplicate entries or failed its ZIP integrity check')
        names = set(entries)
        assets = {name for name in names if name.startswith('assets/') and not name.endswith('/')}
        libraries = sorted(name for name in names if name.startswith('lib/') and name.endswith('.so'))
        if test:
            fixture = (ROOT / 'evals/fixtures/calendar/navigation.json').read_bytes()
            if CALENDAR not in assets or archive.read(CALENDAR) != fixture:
                raise ValueError('Calendar truth is missing from the Android instrumentation package')
            return {'apk_sha256': apk_hash, 'bytes': path.stat().st_size,
                    'entries': len(names), 'calendar_fixture': entry_record(archive, CALENDAR)}

        model = json.loads(archive.read(MODEL_MANIFEST))
        pinned = json.loads((ROOT / 'specs/models/deployed-candidates/vad.json').read_text(encoding='utf-8'))
        components = [*model['files'], *model['license']['notice_files']]
        allowed_assets = {MODEL_MANIFEST, SYNC_SCHEMA, *(MODEL_DIR + entry['path'] for entry in components)}
        unexpected = assets - allowed_assets - STARTUP_PROFILES
        missing = allowed_assets - assets
        if missing or unexpected:
            raise ValueError(f'{path.name} missing assets {sorted(missing)} or has unexpected assets {sorted(unexpected)}')
        if model['files'] != pinned['files'] or model['license']['identifier'] != pinned['license']['identifier']:
            raise ValueError('Android package contains an unapproved VAD graph or license')
        packaged_notices = {(entry['sha256'], entry['bytes']) for entry in model['license']['notice_files']}
        pinned_notices = {(entry['sha256'], entry['bytes']) for entry in pinned['license']['notice_files']}
        if packaged_notices != pinned_notices or not model['runtime'].startswith('onnxruntime-android-'):
            raise ValueError('Android VAD documentation differs from the pinned license or runtime')
        for entry in components:
            observed = entry_record(archive, MODEL_DIR + entry['path'])
            if (observed['sha256'], observed['bytes']) != (entry['sha256'], entry['bytes']):
                raise ValueError(f'Incorrect packaged model asset: {entry["path"]}')
        if archive.read(SYNC_SCHEMA) != (ROOT / 'specs/sync/messages.schema.json').read_bytes():
            raise ValueError('APK sync schema differs from the frozen contract')
        for abi in SUPPORTED_ABIS:
            if {f'lib/{abi}/{name}' for name in REQUIRED_LIBRARIES} - names:
                raise ValueError(f'Missing Android ONNX Runtime libraries for {abi}')
        return {
            'apk_sha256': apk_hash,
            'bytes': path.stat().st_size,
            'entries': len(names),
            'assets': [entry_record(archive, name) for name in sorted(assets)],
            'native_libraries': [entry_record(archive, name) for name in libraries],
            'vad_runtime': model['runtime'],
            'vad_license': model['license']['identifier'],
            'calendar_fixture_present': False,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--release', type=Path, required=True)
    parser.add_argument('--debug', type=Path, required=True)
    parser.add_argument('--instrumentation', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    options = parser.parse_args()
    evidence = {
        'release': audit(options.release), 'debug': audit(options.debug),
        'instrumentation': audit(options.instrumentation, test=True),
    }
    options.out.write_text(json.dumps(evidence, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
