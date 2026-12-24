"""Freeze actual WPS parsing/UI evidence without personal package properties."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import shutil
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/ING/evidence-progress/wps-versions'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    if OUT.exists():
        raise SystemExit('Frozen WPS proof exists; record later changes separately.')
    exports = ROOT / 'artifacts/import/office-versions-v3'
    raw = json.loads((exports / 'export.json').read_text(encoding='utf-8-sig'))
    assert raw['product_name'] == 'WPS Office' and raw['actual_local_com_export']
    assert not raw['existing_document_contents_read'] and not raw['actual_microsoft_word_editor']
    ns = {'cp': 'http://schemas.openxmlformats.org/package/2006/metadata/core-properties',
          'w': 'http://schemas.openxmlformats.org/wordprocessingml/2006/main',
          'app': 'http://schemas.openxmlformats.org/officeDocument/2006/extended-properties'}
    packages = []
    for version in range(1, 6):
        name = f'wps-budget-v{version}.docx'
        original = exports / name
        digest = sha(original)
        assert digest == next(f['sha256'] for f in raw['files'] if f['name'] == name)
        with zipfile.ZipFile(original) as package:
            core = ET.fromstring(package.read('docProps/core.xml'))
            app = ET.fromstring(package.read('docProps/app.xml'))
            document = ET.fromstring(package.read('word/document.xml'))
            paragraphs = [''.join(p.itertext()) for p in document.findall('.//w:body/w:p', ns)]
            revision = core.findtext('cp:revision', namespaces=ns)
            vendor = app.findtext('app:Application', namespaces=ns)
            assert revision == '1' and 'WPS' in vendor
            assert not document.findall('.//w:ins', ns) and not document.findall('.//w:del', ns)
            assert any(f'Proposed ceiling: {version * 100}.00 yuan.' in p for p in paragraphs)
            packages.append({'name': name, 'original_sha256': digest, 'bytes': original.stat().st_size,
                             'package_application': vendor, 'save_counter': revision,
                             'tracked_insertions': 0, 'tracked_deletions': 0,
                             'current_body': '\n'.join(paragraphs).strip()})
    native = json.loads((ROOT / 'artifacts/desktop/wps-versions-native.json').read_text(encoding='utf8'))
    actual = json.loads((ROOT / 'artifacts/import/wps-version-root.json').read_text(encoding='utf8'))
    assert len(native['checks']) == 4 and all(c['passed'] for c in native['checks']) and not native['errors']
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert native['metrics']['actual_wps_exports'] == native['metrics']['all_visible_history_unknown'] == 5
    assert actual['actual_wps_exports'] == 5 and actual['all_parsed_bodies_equal_expected_current_body']
    assert actual['unique_parsed_sources'] == 6 and actual['cold_cached_queries'] == 30
    for body in actual['bodies']:
        assert body['body'] == next(p['current_body'] for p in packages if p['name'] == body['name'])
    tests = (ROOT / '.local/1116-wps-version-root.log').read_text(encoding='utf8')
    assert 'test result: ok. 1 passed; 0 failed; 0 ignored;' in tests
    for suffix in ['clippy', 'native-build']:
        log = (ROOT / f'.local/1116-wps-{suffix}.log').read_text(encoding='utf8')
        assert 'Finished `dev` profile' in log and 'error:' not in log
    OUT.mkdir(parents=True)
    # Deliberate allow-list: do not copy core/app XML, creator names or raw DOCX.
    export = {k: raw[k] for k in ['recorded_at', 'product_name', 'file_version', 'prog_id',
              'app_executable_sha256', 'actual_local_com_export', 'actual_microsoft_word_editor',
              'authored_content', 'existing_document_contents_read', 'track_changes_enabled']}
    export['packages'] = packages
    export['raw_docx_archived'] = False
    export['personal_package_properties_omitted'] = True
    (OUT / 'packages.json').write_text(json.dumps(export, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    for source, destination in [
        ('artifacts/import/wps-version-root.json', 'root.json'),
        ('artifacts/desktop/wps-versions-native.json', 'native.json'),
        ('artifacts/desktop/wps-versions-candidates.png', 'candidates.png'),
        ('artifacts/desktop/wps-versions-history.png', 'history.png'),
    ]:
        shutil.copyfile(ROOT / source, OUT / destination)
    for source, destination in [('version-root', 'root-test.log'), ('native', 'native-test.log'),
                                ('clippy', 'clippy.log'), ('native-build', 'native-build.log')]:
        raw_log = (ROOT / f'.local/1116-wps-{source}.log').read_text(encoding='utf8')
        clean = '\n'.join(line for line in raw_log.splitlines() if not any(word in line for word in
                        ['LNK4099', 'libopenssl_sys', 'sqlcipher_mlock', 'linker stdout:'])) + '\n'
        (OUT / destination).write_text(clean, encoding='utf8')
    files = ['crates/app-runtime/tests/desktop_wps_versions.rs', 'crates/app-runtime/src/desktop_batch_imports.rs',
             'crates/ingestion/src/document_versions.rs', 'crates/ingestion/src/document_version_rules.rs',
             'workers/import/worker.py', 'specs/ingestion/import-runtime.json',
             'evals/modules/ING/export-wps-version-fixtures.ps1', 'evals/modules/UIW/wps-versions-native.cjs',
             'tools/build/record-wps-versions.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'actual_default_root': True,
               'actual_appcontainer_parser': True, 'actual_wps_exports': 5,
               'actual_microsoft_word_editor': False, 'authored_content': True,
               'root_tests_passed': 1, 'native_ui_checks_passed': 4, 'strict_clippy_passed': True,
               'binary_sha256': native['binary_sha256'], 'unique_parsed_sources': 6,
               'byte_duplicates': 1, 'history_unknown': True, 'forced_import_questions': 0,
               'root_query_p95_ms': actual['query_p95_ms'], 'native_ipc_query_p95_ms': native['metrics']['query_p95_ms'],
               'samples_each': 30, 'import_single_ms': actual['import_ms'],
               'raw_docx_archived': False, 'personal_package_properties_archived': False,
               'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['WPS is not Microsoft Word despite its COM Application.Name.',
                          'Authored small corpus, not large-library performance or business adoption proof.',
                          'Save counters and filesystem mtime are not recoverable history or business dates.',
                          'ING-007 complete memory processing remains an unfinished prerequisite.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps(metrics))


if __name__ == '__main__':
    main()
