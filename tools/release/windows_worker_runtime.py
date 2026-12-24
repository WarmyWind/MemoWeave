"""Assemble the relocatable Windows Python workers from the pinned local deployment."""

import argparse
from base64 import urlsafe_b64encode
import hashlib
from importlib.metadata import distribution
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import sys
from zipfile import ZipFile

from windows_pi_runtime import digest, inventory, read_json


ROOT = Path(__file__).resolve().parents[2]
PIN = ROOT / 'packaging/windows-workers.json'
SITE = '.venv/Lib/site-packages'
IMPORT_RUNTIME = 'specs/ingestion/import-runtime.json'
SOURCE_FILES = (
    'workers/import/broker.py', 'workers/import/worker.py',
    'workers/execution/discover.py', 'workers/execution/codex_appserver.py',
    'workers/execution/agy_acp.py',
    'workers/execution/pi_rpc.py', 'workers/execution/hermes_cli.py',
    'workers/execution/process_job.py', 'workers/execution/handshake.py',
    'workers/execution/bridge.py', 'workers/execution/memoweave_mcp.py',
    'workers/execution/pi_memoweave_ext.mjs', 'workers/execution/memoweave_kb_cli.py',
    'workers/inference/host/broker.py', 'workers/inference/host/worker.py',
    'workers/inference/host/tokenizer_broker.py',
    'workers/inference/host/winbox.py', 'specs/ingestion/format-limits.json',
    'specs/models/inference.schema.json', 'specs/reporting/report-ast.schema.json', IMPORT_RUNTIME,
)
PYTHON_FILES = ('python.exe', 'python3.dll', 'python311.dll', 'LICENSE.txt')
TOKEN_METER = 'data/models/token_meter'
TOKEN_METER_NATIVE = '.tools/llama'
VENDOR_MODEL_DIRECTORIES = {('onnxruntime', 'datasets'), ('rapidocr_onnxruntime', 'models')}
MODEL_SUFFIXES = {'.onnx', '.ort', '.gguf', '.safetensors', '.pt', '.tflite'}


def copy_file(source, destination):
    details = source.lstat()
    if not stat.S_ISREG(details.st_mode) or getattr(details, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError(f'Expected a regular local runtime file: {source.name}')
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)


def verify_entries(root, entries):
    for entry in entries:
        relative = Path(entry['path'])
        if relative.is_absolute() or relative.drive or '..' in relative.parts:
            raise ValueError(f'Invalid runtime file: {relative}')
        source = root / relative
        if source.stat().st_size != entry['bytes'] or digest(source) != entry['sha256']:
            raise ValueError(f'Runtime file differs from its pin: {relative}')


def import_pins(payload):
    by_root = {'workspace': payload, 'site_packages': payload / SITE, 'base_python': payload / 'python'}
    for entry in read_json(ROOT / IMPORT_RUNTIME)['files']:
        verify_entries(by_root[entry['root']], [entry])


def copy_interpreter(base, target):
    for name in PYTHON_FILES:
        copy_file(base / name, target / name)
    for subdirectory in ('DLLs', 'Lib'):
        for source in (base / subdirectory).rglob('*'):
            relative = source.relative_to(base)
            if (not source.is_file() or {'site-packages', '__pycache__'} & set(relative.parts)
                    or relative.parts[:2] in (('Lib', 'test'), ('Lib', 'ensurepip'))
                    or source.suffix == '.pyc'):
                continue
            copy_file(source, target / relative)


def copy_visual_cpp_runtime(target, component):
    package = ROOT / component['source_package']
    if not package.is_file() or digest(package) != component['source_sha256']:
        raise ValueError(f'Expected the pinned Microsoft x64 runtime package: {component["source_package"]}')
    with ZipFile(package) as archive:
        for name, expected in component['files'].items():
            entry = archive.getinfo(f'{component["package_directory"]}/{name}')
            if entry.file_size != expected['bytes']:
                raise ValueError(f'Unexpected Microsoft runtime file size: {name}')
            binary = archive.read(entry)
            if hashlib.sha256(binary).hexdigest() != expected['sha256']:
                raise ValueError(f'Unexpected Microsoft runtime file hash: {name}')
            (target / name).write_bytes(binary)


def copy_packages(site, target, pins):
    import_exceptions = {
        entry['path']: entry['sha256'] for entry in read_json(ROOT / IMPORT_RUNTIME)['files']
        if entry['root'] == 'site_packages'
    }
    for name, version in pins.items():
        package = distribution(name)
        if package.version != version or package.locate_file('').resolve() != site or not package.files:
            raise ValueError(f'Expected the pinned local runtime distribution {name}=={version}')
        for entry in package.files:
            if (entry.is_absolute() or '..' in entry.parts or '__pycache__' in entry.parts
                    or entry.suffix == '.pyc' or entry.parts[:2] in VENDOR_MODEL_DIRECTORIES):
                continue
            source = site / entry
            if entry.hash:
                if entry.hash.mode != 'sha256':
                    raise ValueError(f'Unexpected package digest algorithm for {entry}')
                sha256 = digest(source)
                wheel_hash = urlsafe_b64encode(bytes.fromhex(sha256)).rstrip(b'=').decode('ascii')
                if wheel_hash != entry.hash.value and sha256 != import_exceptions.get(entry.as_posix()):
                    raise ValueError(f'Runtime package file differs from its pin: {entry}')
            copy_file(source, target / entry)


def frozen_lab_models():
    candidates = read_json(ROOT / 'specs/models/supported-combinations.json')['windows_candidate']
    return {candidate['name']: read_json(ROOT / candidate['manifest'])
            for candidate in candidates['local_components']}


def verified_model_files(source, pinned):
    if read_json(source / 'manifest.json') != pinned or pinned.get('local_only') is not True:
        raise ValueError(f'Local model differs from its frozen manifest: {source.name}')
    entries = [*pinned['files'], *pinned['license']['notice_files']]
    verify_entries(source, entries)
    return ['manifest.json', *(entry['path'] for entry in entries)]


def copy_lab_models(payload):
    models = frozen_lab_models()
    for name, pinned in models.items():
        source = ROOT / 'data/models' / name
        target = payload / 'data/models' / name
        for file in verified_model_files(source, pinned):
            copy_file(source / file, target / file)
    return list(models)


def token_meter_manifest(pin):
    publisher = read_json(ROOT / pin['publisher_manifest'])
    return {**publisher, 'name': 'token_meter', 'files': [pin['vocabulary']],
            'license': {**publisher['license'], 'attribution': 'Qwen Team; vocabulary derived from Qwen3-4B GGUF Q4_K_M'},
            'runtime': f'llama-tokenize-{pin["llama_version"]}-local-vocabulary-only',
            'conversion_revision': 'gguf-v3-metadata-only-zero-tensors',
            'preprocessing_revision': 'stdio-raw-ids-no-bos-no-special-no-escape-v1',
            'tokenizer_revision': 'qwen3-gguf-raw-no-bos-no-parse-special-v1',
            'max_input_tokens': 24576}


def copy_token_meter(payload, pins):
    pin = pins['token_meter']
    manifest = token_meter_manifest(pin)
    publisher = read_json(ROOT / pin['publisher_manifest'])
    source = ROOT / 'data/models' / publisher['name']
    gguf, = [entry for entry in publisher['files'] if entry['path'].endswith('.gguf')]
    target = payload / TOKEN_METER
    target.mkdir(parents=True)
    # This frozen prefix ends at the final metadata byte, before any tensor
    # descriptors or data. GGUF v3 stores the tensor count at bytes 8–15.
    vocabulary = pin['vocabulary']
    with (source / gguf['path']).open('rb') as stream:
        metadata = bytearray(stream.read(vocabulary['bytes']))
    if len(metadata) != vocabulary['bytes'] or metadata[:8] != b'GGUF\x03\x00\x00\x00':
        raise ValueError('Expected the pinned GGUF v3 vocabulary source')
    metadata[8:16] = bytes(8)
    if hashlib.sha256(metadata).hexdigest() != vocabulary['sha256']:
        raise ValueError('Qwen3 vocabulary differs from the reviewed zero-tensor GGUF')
    (target / vocabulary['path']).write_bytes(metadata)
    for notice in manifest['license']['notice_files']:
        copy_file(source / notice['path'], target / notice['path'])
    (target / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
    verified_model_files(target, manifest)

    native = payload / TOKEN_METER_NATIVE
    for filename in pin['native_files']:
        copy_file(ROOT / TOKEN_METER_NATIVE / filename, native / filename)
    license_text = (ROOT / pin['llama_license']['path']).read_bytes().replace(b'\r\n', b'\n')
    (native / 'LICENSE-llama.cpp').write_bytes(license_text)
    for filename in pins['visual_cpp_runtime']['files']:
        copy_file(payload / 'python' / filename, native / filename)


def verify_model_locations(files):
    for relative in files:
        file = Path(relative)
        if file.suffix.lower() in MODEL_SUFFIXES and file.parts[:2] != ('data', 'models'):
            raise ValueError(f'Model file outside the reviewed model deployment: {relative}')


def verify(folder):
    payload = folder / 'payload'
    manifest = read_json(folder / 'files.json')
    pins = read_json(PIN)
    if (manifest['schema_version'] != 1 or manifest['deployment_pin_sha256'] != digest(PIN)
            or manifest['python'] != pins['python_version'] or manifest['packages'] != pins['packages']
            or manifest['visual_cpp_runtime'] != pins['visual_cpp_runtime']
            or inventory(payload) != manifest['files']):
        raise ValueError('Local worker payload differs from the staged inventory')
    verify_model_locations(manifest['files'])
    for name, expected in pins['visual_cpp_runtime']['files'].items():
        for directory in ('python', TOKEN_METER_NATIVE):
            if manifest['files'].get(f'{directory}/{name}') != expected:
                raise ValueError(f'Microsoft runtime file differs from its pin: {name}')
    meter = pins['token_meter']
    llama_license = {key: meter['llama_license'][key] for key in ('bytes', 'sha256')}
    for filename, expected in {**meter['native_files'], 'LICENSE-llama.cpp': llama_license}.items():
        if manifest['files'].get(f'{TOKEN_METER_NATIVE}/{filename}') != expected:
            raise ValueError(f'Token meter runtime differs from its pin: {filename}')
    import_pins(payload)
    for file in SOURCE_FILES:
        if manifest['files'][file]['sha256'] != digest(ROOT / file):
            raise ValueError(f'Local worker differs from the current source: {file}')
    model_dirs = payload / 'data/models'
    present = {path.name for path in model_dirs.iterdir()} if model_dirs.is_dir() else set()
    lab_models = frozen_lab_models() if manifest['local_test_models'] else {}
    models = {'token_meter': token_meter_manifest(meter), **lab_models}
    if present != set(models) or manifest['local_test_models'] != list(lab_models):
        raise ValueError('Local test model inventory differs')
    for name, pinned in models.items():
        prefix = f'data/models/{name}/'
        observed = {file.removeprefix(prefix) for file in manifest['files'] if file.startswith(prefix)}
        if observed != set(verified_model_files(model_dirs / name, pinned)):
            raise ValueError(f'Local component has unlisted files: {name}')
    return payload, manifest


def stage(folder, local_test_models=False):
    pins = read_json(PIN)
    site = (ROOT / SITE).resolve(strict=True)
    if os.name != 'nt' or pins['schema_version'] != 1 or platform.python_version() != pins['python_version']:
        raise ValueError('Build with the pinned Windows Python runtime')
    if Path(sys.prefix).resolve() != (ROOT / '.venv').resolve():
        raise ValueError('Build with the project runtime environment')
    folder.mkdir()
    payload = folder / 'payload'
    copy_interpreter(Path(sys.base_prefix), payload / 'python')
    copy_visual_cpp_runtime(payload / 'python', pins['visual_cpp_runtime'])
    copy_packages(site, payload / SITE, pins['packages'])
    import_workspace = [entry for entry in read_json(ROOT / IMPORT_RUNTIME)['files']
                        if entry['root'] == 'workspace']
    verify_entries(ROOT, import_workspace)
    files_to_copy = set(SOURCE_FILES) | {entry['path'] for entry in import_workspace}
    for file in sorted(files_to_copy):
        copy_file(ROOT / file, payload / file)
    import_pins(payload)
    copy_token_meter(payload, pins)
    models = copy_lab_models(payload) if local_test_models else []
    files = inventory(payload)
    verify_model_locations(files)
    manifest = {'schema_version': 1, 'deployment_pin_sha256': digest(PIN), 'python': pins['python_version'],
                'packages': pins['packages'], 'visual_cpp_runtime': pins['visual_cpp_runtime'],
                'local_test_models': models, 'files': files}
    (folder / 'files.json').write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'files': len(files), 'bytes': sum(file['bytes'] for file in files.values()),
                      'local_test_models': models}))
    return verify(folder)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--local-test-models', action='store_true',
                        help='Copy the five reviewed local models for an isolated installation test')
    args = parser.parse_args()
    stage(args.output.resolve(), args.local_test_models)


if __name__ == '__main__':
    main()
