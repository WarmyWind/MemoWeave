"""Inventory a Windows x64 candidate from locked Rust and installed npm inputs."""

import argparse
import base64
from collections import defaultdict
import gzip
import hashlib
from importlib.metadata import distributions
import json
import os
from pathlib import Path
import re
import subprocess
import struct
import tempfile
import tomllib
from urllib.parse import quote

from windows_pi_runtime import inventory, verify as verified_pi_payload
from windows_worker_runtime import SITE as WORKER_SITE, TOKEN_METER, TOKEN_METER_NATIVE, verify as verified_worker_payload


ROOT = Path(__file__).resolve().parents[2]


def digest(path: Path) -> str:
    with path.open('rb') as content:
        return hashlib.file_digest(content, 'sha256').hexdigest()


def encoded(value) -> bytes:
    return json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True).encode('utf-8') + b'\n'


def read_json(path: Path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def property_value(name, value):
    return {'name': name, 'value': value}


def sha256(value):
    return {'alg': 'SHA-256', 'content': value}


def rust_components(metadata, lock, cache):
    packages = {p['id']: p for p in metadata['packages']}
    nodes = {node['id']: node for node in metadata['resolve']['nodes']}
    main = next(p['id'] for p in packages.values() if p['name'] == 'memoweave-desktop')
    entries = {(p['name'], p['version'], p.get('source')): p for p in lock['package']}
    modes = defaultdict(set)
    dependency_ids = defaultdict(set)
    pending = [(main, 'runtime_graph')]
    while pending:
        package_id, mode = pending.pop()
        if mode in modes[package_id]:
            continue
        modes[package_id].add(mode)
        for dependency in nodes[package_id]['deps']:
            target = dependency['pkg']
            proc_macro = any('proc-macro' in item['kind'] for item in packages[target]['targets'])
            for edge in dependency['dep_kinds']:
                if edge['kind'] == 'dev':
                    continue
                dependency_ids[package_id].add(target)
                build_only = edge['kind'] == 'build' or proc_macro
                pending.append((target, 'build_graph' if build_only else mode))

    references = {}
    components = []
    for package_id in modes:
        detail = packages[package_id]
        name, version, source = detail['name'], detail['version'], detail['source']
        locked = entries[name, version, source]
        reference = f'cargo:{name}@{version}'
        if reference in references.values():
            raise ValueError(f'multiple Cargo sources for {name} {version}')
        references[package_id] = reference
        item = {
            'bom-ref': reference, 'type': 'library', 'name': name, 'version': version,
            'properties': [property_value('memoweave:cargo:reachability', ','.join(sorted(modes[package_id])))],
        }
        if source is not None:
            checksum = locked['checksum']
            package_name = f'{name}-{version}.crate'
            candidates = list(cache.glob(f'*/{package_name}'))
            if not any(digest(path) == checksum for path in candidates):
                raise ValueError(f'locked Cargo archive unavailable or changed: {package_name}')
            item['purl'] = f'pkg:cargo/{quote(name, safe="")}@{quote(version, safe="")}'
            item['hashes'] = [sha256(checksum)]
            item['properties'].append(property_value('memoweave:hash:scope', 'Cargo source archive'))
            if not detail['license']:
                raise ValueError(f'Cargo archive lacks a declared license expression: {package_name}')
            item['licenses'] = [{'expression': detail['license'].replace('/', ' OR ')}]
        components.append(item)

    graph = {
        references[package_id]: {references[target] for target in dependency_ids[package_id]}
        for package_id in modes
    }
    return components, graph, references[main]


def npm_components(bom, lock, namespace):
    component = bom['metadata']['component']
    refs = {item['bom-ref']: f"{namespace}:{item['bom-ref']}" for item in [component, *bom['components']]}
    components = {}
    paths = set()
    for item in [component, *bom['components']]:
        package_path = next(prop['value'] for prop in item['properties'] if prop['name'] == 'cdx:npm:package:path')
        if package_path in paths:
            raise ValueError(f'duplicate npm package path: {package_path}')
        paths.add(package_path)
        package = lock['packages'][package_path]
        if package['version'] != item['version']:
            raise ValueError(f'npm version differs from lock: {package_path}')
        if item is not component:
            hashes = [f"{h['alg'].replace('-', '').lower()}-{base64.b64encode(bytes.fromhex(h['content'])).decode('ascii')}"
                      for h in item.get('hashes', [])]
            if not item.get('licenses') or not set(hashes).intersection(package['integrity'].split()):
                raise ValueError(f'npm license or lock integrity check failed: {package_path}')
        ref = refs[item['bom-ref']]
        current = components.get(ref)
        if current is None:
            components[ref] = {**item, 'bom-ref': ref}
            continue
        # npm assigns the same BOM reference to identical packages installed
        # in several dependency subtrees. Keep each path and all resolved edges.
        keys = ('type', 'name', 'version', 'purl', 'hashes', 'licenses')
        if ref == refs[component['bom-ref']] or any(current.get(key) != item.get(key) for key in keys):
            raise ValueError(f'conflicting npm component reference: {ref}')
        current['properties'] = [*current['properties'], *(
            prop for prop in item['properties'] if prop not in current['properties'])]
    graph = {}
    for item in bom['dependencies']:
        parent, children = item['ref'], item.get('dependsOn', [])
        if parent not in refs or any(child not in refs for child in children):
            raise ValueError('dangling npm dependency')
        graph.setdefault(refs[parent], set()).update(refs[child] for child in children)
    return list(components.values()), graph, refs[component['bom-ref']]


def pe_component(reference, name, path):
    with path.open('rb') as file:
        if file.read(2) != b'MZ':
            raise ValueError(f'{name} is not a Windows executable')
        file.seek(0x3c)
        file.seek(struct.unpack('<I', file.read(4))[0])
        signature, machine = struct.unpack('<4sH', file.read(6))
        if signature != b'PE\0\0':
            raise ValueError(f'{name} has an invalid PE signature')
    return {
        'bom-ref': reference, 'type': 'file', 'name': name, 'hashes': [sha256(digest(path))],
        'properties': [property_value('memoweave:file:bytes', str(path.stat().st_size)),
                       property_value('memoweave:pe:machine', f'0x{machine:04x}')],
    }


def pe_product_version(path):
    environment = {**os.environ, 'MEMOWEAVE_AUDIT_PE_VERSION_PATH': str(path.resolve(strict=True))}
    result = subprocess.run(
        ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
         '(Get-Item -LiteralPath $env:MEMOWEAVE_AUDIT_PE_VERSION_PATH -ErrorAction Stop).VersionInfo.ProductVersion'],
        env=environment, capture_output=True, check=True, text=True, encoding='utf-8', errors='replace', timeout=25,
    )
    version = result.stdout.strip()
    if not re.fullmatch(r'[0-9][0-9A-Za-z.+-]{1,63}', version):
        raise ValueError(f'No valid PE product version in {path.name}')
    return version


def pe_imports(tool, program):
    result = subprocess.run([str(tool), '/dump', '/dependents', str(program)],
                            capture_output=True, check=True, text=True, encoding='utf-8', errors='replace')
    names = {name.lower() for name in re.findall(r'^\s+([\w.-]+\.dll)\s*$', result.stdout, re.MULTILINE)}
    if not names:
        raise ValueError('no native PE imports found')
    return sorted(names), result.stdout


def python_components(stage):
    from packaging.requirements import Requirement
    from packaging.utils import canonicalize_name

    payload, manifest = verified_worker_payload(stage)
    packages = {canonicalize_name(package.metadata['Name']): package
                for package in distributions(path=[str(payload / WORKER_SITE)])}
    if {name: package.version for name, package in packages.items()} != manifest['packages']:
        raise ValueError('Staged Python metadata differs from the package pins')
    root = pe_component('runtime:python', 'CPython', payload / 'python/python.exe')
    if property_value('memoweave:pe:machine', '0x8664') not in root['properties']:
        raise ValueError('The bundled Python interpreter is not Windows x64')
    root.update(type='framework', version=manifest['python'], licenses=[{'license': {'id': 'PSF-2.0'}}])
    crt = manifest['visual_cpp_runtime']
    crt_component = {'bom-ref': 'runtime:msvc-v143-x64', 'type': 'library', 'name': 'Microsoft Visual C++ Runtime',
                     'version': crt['version'], 'hashes': [sha256(crt['source_sha256'])],
                     'licenses': [{'license': {'name': 'Microsoft Visual Studio 2022 redistributable code',
                                               'url': crt['license_url']}}],
                     'properties': [property_value('memoweave:hash:scope', 'Microsoft x64 runtime source package')]}
    references = {name: f'pypi:{name}@{package.version}' for name, package in packages.items()}
    vocabulary_manifest = read_json(payload / TOKEN_METER / 'manifest.json')
    vocabulary = vocabulary_manifest['files'][0]
    tokenizer = pe_component('runtime:llama-tokenize', 'llama.cpp tokenizer', payload / TOKEN_METER_NATIVE / 'llama-tokenize.exe')
    tokenizer.update(type='library', version=vocabulary_manifest['runtime'].split('-')[2], licenses=[{'license': {'id': 'MIT'}}])
    openmp = pe_component('runtime:llvm-openmp', 'LLVM OpenMP Runtime', payload / TOKEN_METER_NATIVE / 'libomp.dll')
    openmp.update(type='library', licenses=[{'expression': 'Apache-2.0 WITH LLVM-exception'}])
    vocabulary_component = {
        'bom-ref': 'data:qwen3-token-vocabulary', 'type': 'data', 'name': 'Qwen3-4B token vocabulary',
        'version': vocabulary_manifest['revision'], 'hashes': [sha256(vocabulary['sha256'])],
        'licenses': [{'license': {'id': 'Apache-2.0'}}],
        'properties': [property_value('memoweave:gguf:weight-tensors', '0')],
    }
    components = [root, crt_component, tokenizer, openmp, vocabulary_component]
    graph = {
        root['bom-ref']: {*references.values(), crt_component['bom-ref'], tokenizer['bom-ref']},
        tokenizer['bom-ref']: {crt_component['bom-ref'], openmp['bom-ref'], vocabulary_component['bom-ref']},
    }
    for name, package in packages.items():
        metadata = package.metadata
        metadata_file = next(file for file in package.files if file.name == 'METADATA'
                             and file.parent.name.endswith('.dist-info'))
        metadata_hash = manifest['files'][f'{WORKER_SITE}/{metadata_file.as_posix()}']['sha256']
        expression = metadata.get('License-Expression')
        if expression:
            licenses = [{'expression': expression}]
        else:
            declaration = (metadata.get('License') or '').strip().splitlines()
            classifiers = [classifier.rsplit(' :: ', 1)[-1] for classifier in metadata.get_all('Classifier', [])
                           if classifier.startswith('License :: OSI Approved :: ')]
            licenses = [{'license': {'name': label}} for label in (declaration[:1] or classifiers)]
        if not licenses:
            raise ValueError(f'Python distribution lacks a declared license: {name}')
        reference = references[name]
        components.append({'bom-ref': reference, 'type': 'library', 'name': metadata['Name'],
                           'version': package.version, 'purl': f'pkg:pypi/{name}@{package.version}',
                           'licenses': licenses,
                           'properties': [property_value('memoweave:pypi:metadata-sha256', metadata_hash)]})
        requirements = [Requirement(item) for item in package.requires or []]
        dependencies = set()
        for requirement in requirements:
            if requirement.marker and not requirement.marker.evaluate({'extra': ''}):
                continue
            dependency = canonicalize_name(requirement.name)
            if dependency not in packages or packages[dependency].version not in requirement.specifier:
                raise ValueError(f'Unsatisfied Windows Python dependency in {name}: {requirement}')
            dependencies.add(references[dependency])
        graph[reference] = dependencies
    return components, graph, root['bom-ref'], manifest


def inspect_nsis_archive(extractor, installer, output, program, bootstrapper, pi_files, worker_files=None):
    output.mkdir(parents=True)
    result = subprocess.run(
        [str(extractor), 'x', '-y', '-bb0', '-bsp0', '-sccUTF-8', f'-o{output}', '--', str(installer)],
        capture_output=True, text=True, encoding='utf-8', errors='replace', check=True,
    )
    extracted = inventory(output)
    payload = {f'pi-runtime/{name}': descriptor for name, descriptor in pi_files.items()}
    files = {'memoweave-desktop.exe': program,
             '$TEMP/MicrosoftEdgeWebview2Setup.exe': bootstrapper}
    if worker_files is not None:
        for binary in ('screen-worker.exe', 'window-control-worker.exe'):
            files[f'native-workers/{binary}'] = program.parent / binary
        payload.update({f'local-runtime/{name}': descriptor for name, descriptor in worker_files.items()})
        if read_json(output / 'local-workers.json') != {'schema_version': 2}:
            raise ValueError('The installer worker descriptor is not relocatable')
        payload['local-workers.json'] = extracted['local-workers.json']
    expected = {**payload, **{name: {'bytes': file.stat().st_size, 'sha256': digest(file)}
                              for name, file in files.items()}}
    installer_assets = (
        '$PLUGINSDIR/modern-wizard.bmp', '$PLUGINSDIR/nsDialogs.dll',
        '$PLUGINSDIR/nsis_tauri_utils.dll', '$PLUGINSDIR/StartMenu.dll', '$PLUGINSDIR/System.dll',
    )
    if extracted.keys() != expected.keys() | set(installer_assets):
        raise ValueError('The standard NSIS archive has a missing or unexpected extractable file')
    for name, descriptor in expected.items():
        if extracted[name] != descriptor:
            raise ValueError(f'Extracted NSIS archive differs from the locked input: {name}')
    evidence = {
        'extractor': result.stdout.strip().splitlines()[0],
        'installer_sha256': digest(installer),
        'file_count': len(extracted),
        'bytes': sum(file['bytes'] for file in extracted.values()),
        'program': extracted['memoweave-desktop.exe'],
        'webview2_bootstrapper': extracted['$TEMP/MicrosoftEdgeWebview2Setup.exe'],
        'matched_pi_files': len(pi_files),
        'installer_assets': {name: extracted[name] for name in installer_assets},
        'scope': 'Extractable files in the standard NSIS archive. Installation and uninstallation are verified separately.',
    }
    if worker_files is not None:
        evidence['matched_worker_files'] = len(worker_files)
        evidence['worker_descriptor'] = extracted['local-workers.json']
        evidence['native_workers'] = {key: extracted[key] for key in files if key.startswith('native-workers/')}
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cargo-metadata', type=Path, required=True)
    parser.add_argument('--cargo-registry-cache', type=Path, required=True)
    parser.add_argument('--npm-bom', type=Path, required=True)
    parser.add_argument('--program', type=Path, required=True)
    parser.add_argument('--installer', type=Path, required=True)
    parser.add_argument('--webview-bootstrapper', type=Path, required=True)
    parser.add_argument('--pe-tool', type=Path, required=True)
    parser.add_argument('--pi-runtime', type=Path, help='Verified staged Pi and Node installer resources')
    parser.add_argument('--worker-runtime', type=Path, help='Verified staged Windows Python installer resources')
    parser.add_argument('--nsis-extractor', type=Path, help='7-Zip executable for extracting the standard installer')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    product_version = pe_product_version(args.program)
    installer_version = pe_product_version(args.installer)
    if product_version != installer_version:
        raise ValueError(f'Windows product version mismatch: program {product_version}, installer {installer_version}')
    if args.nsis_extractor and not args.pi_runtime:
        parser.error('--nsis-extractor needs the verified --pi-runtime stage')
    metadata = read_json(args.cargo_metadata)
    cargo_lock = ROOT / 'Cargo.lock'
    npm_lock = ROOT / 'apps/windows/package-lock.json'
    with cargo_lock.open('rb') as lock:
        rust, rust_graph, rust_root = rust_components(metadata, tomllib.load(lock), args.cargo_registry_cache)
    web, web_graph, web_root = npm_components(read_json(args.npm_bom), read_json(npm_lock), 'web')
    imports, pe_report = pe_imports(args.pe_tool, args.program)
    pi = []
    pi_graph = {}
    pi_roots = set()
    pi_evidence = {}
    node_imports = []
    if args.pi_runtime:
        payload, pi_manifest = verified_pi_payload(args.pi_runtime)
        pi_lock = payload / 'workers/agent/package-lock.json'
        pi_bom = read_json(args.pi_runtime / 'npm-cyclonedx.json')
        pi, pi_graph, pi_root = npm_components(pi_bom, read_json(pi_lock), 'pi')
        node = pe_component('runtime:node', 'Node.js', payload / 'node.exe')
        if property_value('memoweave:pe:machine', '0x8664') not in node['properties']:
            raise ValueError('the bundled Node runtime is not Windows x64')
        node.update(type='framework', version=pi_manifest['node_version'],
                    licenses=[{'license': {'id': 'MIT'}}])
        node_imports, node_report = pe_imports(args.pe_tool, payload / 'node.exe')
        pi_graph[pi_root].add(node['bom-ref'])
        pi_graph[node['bom-ref']] = {f'win32:{name}' for name in node_imports}
        pi_evidence = {
            'pi_npm_runtime_packages': len(pi) - 1,
            'pi_npm_installed_package_paths': len(pi_bom['components']),
            'pi_npm_lock_sha256': digest(pi_lock),
            'pi_runtime_file_count': len(pi_manifest['files']),
            'pi_runtime_bytes': sum(item['bytes'] for item in pi_manifest['files'].values()),
            'pi_runtime_inventory_sha256': digest(args.pi_runtime / 'files.json'),
            'node_pe_imports': node_imports,
        }
        pi.append(node)
        pi_roots.add(pi_root)
    worker = []
    worker_graph = {}
    worker_roots = set()
    worker_evidence = {}
    if args.worker_runtime:
        worker, worker_graph, worker_root, worker_manifest = python_components(args.worker_runtime)
        worker_roots.add(worker_root)
        worker_evidence = {
            'python_runtime_packages': len(worker_manifest['packages']),
            'worker_runtime_file_count': len(worker_manifest['files']),
            'worker_runtime_bytes': sum(item['bytes'] for item in worker_manifest['files'].values()),
            'worker_runtime_inventory_sha256': digest(args.worker_runtime / 'files.json'),
            'worker_local_test_models': worker_manifest['local_test_models'],
            'worker_token_vocabulary': worker_manifest['files'][f'{TOKEN_METER}/Qwen3-4B-vocab.gguf'],
            'visual_cpp_runtime': worker_manifest['visual_cpp_runtime'],
        }
    system = [
        {'bom-ref': f'win32:{name}', 'type': 'library', 'name': name,
         'properties': [property_value('memoweave:distribution', 'expected from Windows')]}
        for name in sorted(set(imports) | set(node_imports))
    ]
    launcher = dict(pe_component('file:installer', 'MemoWeave x64 NSIS candidate', args.installer),
                    version=installer_version)
    bootstrap = pe_component('file:webview2-bootstrapper', 'Microsoft Edge WebView2 bootstrapper', args.webview_bootstrapper)
    program = dict(pe_component('app:windows-x64', 'MemoWeave for Windows', args.program), type='application')
    if property_value('memoweave:pe:machine', '0x8664') not in program['properties']:
        raise ValueError('the candidate program is not Windows x64')
    program['version'] = product_version
    components = sorted([*rust, *web, *pi, *worker, *system, launcher, bootstrap], key=lambda item: item['bom-ref'])
    references = {item['bom-ref'] for item in [program, *components]}
    graph = rust_graph | web_graph | pi_graph | worker_graph | {
        program['bom-ref']: {rust_root, web_root, *pi_roots, *worker_roots, *(f'win32:{name}' for name in imports)},
        launcher['bom-ref']: {program['bom-ref'], bootstrap['bom-ref']},
    }
    if len(references) != len(components) + 1 or set(graph) - references:
        raise ValueError('invalid candidate component identities')
    if any(targets - references for targets in graph.values()):
        raise ValueError('dangling candidate dependency')
    bom = {
        '$schema': 'https://cyclonedx.org/schema/bom-1.6.schema.json',
        'bomFormat': 'CycloneDX', 'specVersion': '1.6', 'version': 1,
        'metadata': {'component': program}, 'components': components,
        'dependencies': [{'ref': ref, 'dependsOn': sorted(graph.get(ref, set()))} for ref in sorted(references)],
    }
    raw = encoded(bom)
    evidence = {
        'program': program, 'installer': launcher, 'webview_bootstrapper': bootstrap,
        'uncompressed_bom_sha256': hashlib.sha256(raw).hexdigest(),
        'cargo_lock_sha256': digest(cargo_lock), 'npm_lock_sha256': digest(npm_lock),
        'components': len(components), 'dependency_edges': sum(len(targets) for targets in graph.values()),
        'checked_cargo_archives': sum('hashes' in item for item in rust),
        'rust_packages_including_build_graph': len(rust), 'npm_runtime_packages': len(web) - 1,
        'native_pe_imports': imports,
        **pi_evidence,
        **worker_evidence,
        'scope': ('Locked Rust source archives and reachability, packaged npm dependencies, candidate file hashes, '
                  'and PE imports. Runtime components distributed separately from the x64 installer are outside this inventory.'),
    }
    args.out.mkdir(parents=True)
    if args.nsis_extractor:
        extractor = args.nsis_extractor.resolve(strict=True)
        installer = args.installer.resolve(strict=True)
        if args.worker_runtime:
            with tempfile.TemporaryDirectory(prefix='nsis-extracted-', dir=args.out.resolve()) as folder:
                archive = inspect_nsis_archive(extractor, installer, Path(folder) / 'payload', args.program,
                                               args.webview_bootstrapper, pi_manifest['files'],
                                               worker_manifest['files'])
        else:
            archive = inspect_nsis_archive(extractor, installer, args.out.resolve() / 'nsis-extracted',
                                           args.program, args.webview_bootstrapper, pi_manifest['files'])
    (args.out / 'windows-x64-candidate-sbom.json.gz').write_bytes(gzip.compress(raw, mtime=0))
    (args.out / 'windows-x64-candidate-sbom-evidence.json').write_bytes(encoded(evidence))
    (args.out / 'pe-imports.log').write_text(pe_report.strip() + '\n', encoding='utf-8')
    if args.pi_runtime:
        (args.out / 'pi-runtime-files.json.gz').write_bytes(gzip.compress(
            (args.pi_runtime / 'files.json').read_bytes(), mtime=0))
        (args.out / 'node-pe-imports.log').write_text(node_report.strip() + '\n', encoding='utf-8')
    if args.worker_runtime:
        (args.out / 'worker-runtime-files.json.gz').write_bytes(gzip.compress(
            (args.worker_runtime / 'files.json').read_bytes(), mtime=0))
    if args.nsis_extractor:
        (args.out / 'nsis-archive-audit.json').write_bytes(encoded(archive))
    print(json.dumps({key: evidence[key] for key in ('components', 'dependency_edges', 'checked_cargo_archives', 'npm_runtime_packages')}))


if __name__ == '__main__':
    main()
