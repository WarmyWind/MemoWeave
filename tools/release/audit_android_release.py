"""Verify an Android APK, CycloneDX runtime graph and resolved Maven artifacts."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import parse_qs, urlsplit, unquote
import zipfile

from audit_android_payload import audit, entry_record, SUPPORTED_ABIS


def file_record(path):
    with path.open('rb') as stream:
        sha256 = hashlib.file_digest(stream, 'sha256').hexdigest()
    return {'name': path.name, 'bytes': path.stat().st_size, 'sha256': sha256}


def apk_identity(aapt, apk):
    manifest = subprocess.run([aapt, 'dump', 'badging', apk], check=True,
                              capture_output=True, encoding='utf-8').stdout
    package = re.search(r"^package: name='([^']+)' versionCode='(\d+)' versionName='([^']+)'", manifest, re.M)
    minimum = re.search(r"^sdkVersion:'(\d+)'", manifest, re.M)
    target = re.search(r"^targetSdkVersion:'(\d+)'", manifest, re.M)
    native = re.search(r'^native-code: (.+)$', manifest, re.M)
    if not all((package, minimum, target, native)):
        raise ValueError('The APK manifest does not identify its package and SDK support')
    abis = sorted(re.findall(r"'([^']+)'", native[1]))
    if set(abis) != SUPPORTED_ABIS:
        raise ValueError(f'Unexpected APK ABI set: {abis}')
    return {'application_id': package[1], 'version_code': int(package[2]), 'version': package[3],
            'minimum_sdk': int(minimum[1]), 'target_sdk': int(target[1]), 'abis': abis}


def runtime_graph(bom, identity):
    app = bom['metadata']['component']
    if ((bom['bomFormat'], bom['specVersion'], app['type']) != ('CycloneDX', '1.6', 'application')
            or (app['name'], app['version']) != (identity['application_id'], identity['version'])):
        raise ValueError('The SBOM does not identify the APK application and version')
    components = bom['components']
    root = app['bom-ref']
    references = {root, *(component['bom-ref'] for component in components)}
    graph = {edge['ref']: edge.get('dependsOn', []) for edge in bom['dependencies']}
    if (not components or len(references) != len(components) + 1 or set(graph) != references
            or len(graph) != len(bom['dependencies'])
            or any(child not in references for children in graph.values() for child in children)):
        raise ValueError('The SBOM runtime graph contains missing or duplicate references')
    visited = set()
    frontier = [root]
    while frontier:
        ref = frontier.pop()
        if ref not in visited:
            visited.add(ref)
            frontier.extend(graph[ref])
    if visited != references:
        raise ValueError('The SBOM includes components outside the application dependency graph')
    return components, sum(len(children) for children in graph.values())


def resolved_artifact(component, cache, owners):
    package_url = urlsplit(component['purl'])
    coordinates = re.fullmatch(r'maven/([^/]+)/([^/]+)@([^/]+)', unquote(package_url.path))
    parameters = parse_qs(package_url.query)
    extension = parameters.get('type', ['jar'])[0]
    hashes = {item['alg']: item['content'] for item in component.get('hashes', [])}
    if (package_url.scheme != 'pkg' or not coordinates or extension not in {'aar', 'jar', 'pom'}
            or any(not re.fullmatch(r'[A-Za-z0-9_.+-]+', field) or field in {'.', '..'}
                   for field in coordinates.groups())):
        raise ValueError(f'Unsupported Maven component {component["purl"]}')
    if extension == 'pom' and 'SHA-256' not in hashes:
        return False
    group, name, version = coordinates.groups()
    # Gradle variant metadata may select a file such as animation-release.aar.
    matches = [candidate for candidate in (cache / group / name / version).glob(f'*/*.{extension}')
               if file_record(candidate)['sha256'] == hashes.get('SHA-256')]
    if len(matches) != 1:
        raise ValueError(f'Resolved artifact did not match the SBOM SHA-256: {component["purl"]}')
    if extension == 'aar':
        with zipfile.ZipFile(matches[0]) as aar:
            for entry in aar.namelist():
                if entry.startswith('jni/') and entry.endswith('.so'):
                    path = 'lib/' + entry.removeprefix('jni/')
                    if path in owners:
                        raise ValueError(f'Duplicate native library in runtime dependencies: {path}')
                    owners[path] = {'component': component['purl'], 'entry': entry,
                                    'sha256': entry_record(aar, entry)['sha256']}
    return True


def audit_release(apk, sbom, cache, aapt):
    release = audit(apk)
    identity = apk_identity(aapt, apk)
    components, edge_count = runtime_graph(json.loads(sbom.read_text(encoding='utf-8')), identity)
    owners = {}
    verified_artifacts = 0
    licenses = Counter()
    for component in components:
        properties = {item['name']: item['value'] for item in component.get('properties', [])}
        if (properties.get('cdx:maven:package:test') != 'false'
                or 'cdx:maven:package:metadata-unresolved' in properties or not component.get('licenses')):
            raise ValueError(f'Unexpected test component or incomplete license metadata: {component["purl"]}')
        for choice in component['licenses']:
            license_entry = choice.get('license', {})
            licenses[choice.get('expression') or license_entry.get('id') or license_entry['name']] += 1
        verified_artifacts += resolved_artifact(component, cache, owners)
    packaged = {library['path']: library['sha256'] for library in release['native_libraries']}
    if packaged != {path: owner['sha256'] for path, owner in owners.items()}:
        raise ValueError('Packaged native libraries do not match the resolved AAR entries by path and SHA-256')
    onnx_prefix = 'pkg:maven/com.microsoft.onnxruntime/onnxruntime-android@'
    onnx = [component for component in components if component['purl'].startswith(onnx_prefix)]
    if len(onnx) != 1 or release['vad_runtime'] != f'onnxruntime-android-{onnx[0]["version"]}-cpu':
        raise ValueError('The VAD manifest does not match the resolved ONNX Runtime version')
    return {
        'apk': {**identity, **release},
        'runtime_sbom': {**file_record(sbom), 'format': 'CycloneDX 1.6', 'components': len(components),
                         'dependency_edges': edge_count, 'verified_artifacts': verified_artifacts,
                         'metadata_only_components': len(components) - verified_artifacts,
                         'declared_licenses': dict(sorted(licenses.items()))},
        'native_library_origins': dict(sorted(owners.items())),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--apk', type=Path, required=True)
    parser.add_argument('--sbom', type=Path, required=True)
    parser.add_argument('--gradle-cache', type=Path, required=True, help='Gradle modules-2/files-2.1 directory')
    parser.add_argument('--aapt', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    options = parser.parse_args()
    report = audit_release(options.apk, options.sbom, options.gradle_cache, options.aapt)
    options.out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
