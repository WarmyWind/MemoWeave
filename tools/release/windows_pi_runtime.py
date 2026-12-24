"""Stage or verify the Windows Pi files included in the installer."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess


ROOT = Path(__file__).resolve().parents[2]
PIN = ROOT / 'specs/models/pi-runtime.json'
NODE = ROOT / '.tools/agent-node'
ENTRY = 'workers/agent'


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read_json(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def verify_pins(runtime):
    pinned = read_json(PIN)
    files = {'node.exe': pinned['node_sha256'], **pinned['files']}
    for relative, expected in files.items():
        if digest(runtime / relative) != expected:
            raise ValueError(f'Pi runtime differs from its pinned input: {relative}')


def inventory(runtime):
    files = {}
    for path in sorted(runtime.rglob('*')):
        relative = path.relative_to(runtime).as_posix()
        details = path.lstat()
        if getattr(details, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError(f'Reparse point in runtime payload: {relative}')
        if stat.S_ISDIR(details.st_mode):
            continue
        if not stat.S_ISREG(details.st_mode):
            raise ValueError(f'Unexpected entry in runtime payload: {relative}')
        files[relative] = {'sha256': digest(path), 'bytes': details.st_size}
    if len({name.casefold() for name in files}) != len(files):
        raise ValueError('Runtime payload paths collide on Windows')
    return files


def verify(folder):
    runtime = folder / 'payload'
    manifest = read_json(folder / 'files.json')
    verify_pins(runtime)
    if inventory(runtime) != manifest['files']:
        raise ValueError('Pi runtime payload differs from the staged inventory')
    return runtime, manifest


def stage(folder):
    folder.mkdir(parents=True)
    runtime = folder / 'payload'
    worker = runtime / ENTRY
    worker.mkdir(parents=True)
    pinned = read_json(PIN)
    for relative in ['node.exe', 'LICENSE']:
        shutil.copyfile(NODE / relative, runtime / relative)
    shutil.copyfile(ROOT / ENTRY / 'package.json', worker / 'package.json')
    for relative in pinned['files']:
        if '/node_modules/' not in relative:
            shutil.copyfile(ROOT / relative, runtime / relative)

    npm = [str(runtime / 'node.exe'), str(NODE / 'node_modules/npm/bin/npm-cli.js')]
    # A new installation uses the exact lock and npm's archive integrity checks.
    # Lifecycle scripts and package shims are unnecessary for the worker.
    subprocess.run([*npm, 'ci', '--offline', '--omit=dev', '--ignore-scripts', '--no-bin-links',
                    '--no-audit', '--no-fund'], cwd=worker, check=True)
    verify_pins(runtime)
    with (folder / 'npm-cyclonedx.json').open('wb') as output:
        subprocess.run([*npm, 'sbom', '--omit=dev', '--sbom-format=cyclonedx'], cwd=worker,
                        stdout=output, check=True)

    files = inventory(runtime)
    manifest = {
        'schema_version': 1,
        'pi_version': pinned['pi_version'],
        'node_version': pinned['node_version'],
        'node_license': 'LICENSE',
        'files': files,
    }
    with (folder / 'files.json').open('w', encoding='utf-8', newline='\n') as output:
        json.dump(manifest, output, indent=2)
        output.write('\n')
    print(f"Staged {len(files)} files and {sum(item['bytes'] for item in files.values())} bytes")
    return runtime, manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    if os.name != 'nt':
        parser.error('The Pi distribution is built on Windows.')
    stage(args.output.resolve())


if __name__ == '__main__':
    main()
