"""Freeze paged originals and configured Sol drafts without accepting AGT-004."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/AGT/evidence-progress/original-source'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')


def log(name, target):
    text = (ROOT / '.local' / name).read_text(encoding='utf-8')
    (OUT / target).write_text('\n'.join(line for line in text.splitlines()
        if len(line) < 2000 and not any(term in line for term in
        ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf-8')
    return text


def main():
    global OUT
    destination = OUT
    assert not destination.exists(), 'Frozen evidence is immutable; create another increment.'
    native_dir = ROOT / 'artifacts/agent/original-source-native'
    control_dir = ROOT / 'artifacts/agent/original-reader'
    native, controls, large = (read(path) for path in [native_dir / 'native.json',
        control_dir / 'native.json', control_dir / 'large-performance.json'])
    assert len(native['checks']) == 4 and all(check['passed'] for check in native['checks'])
    assert native['errors'] == [] and native['model'] == 'gpt-6.1-sol'
    assert native['actual_pi_ai_codex_auth'] and native['actual_default_root']
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    assert controls['complete'] and controls['literal_tail_verified']
    assert controls['revision_mutation_is_explicit_native_fixture_producer']
    assert large['complete'] and large['input_bytes'] > 1 << 20
    assert large['samples'] == 30 and large['samples_per_position'] == 10
    assert large['literal_tail_verified'] and large['gaps'] == []
    process = read(control_dir / 'process-samples.json')
    assert process['test_exit_code'] == 0 and process['samples'] > 0
    assert process['remaining_observed_pids'] == []
    OUT = ROOT / '.local' / f'original-source-freeze-{uuid.uuid4()}'
    OUT.mkdir(parents=True)
    for source, target in [(native_dir / 'native.json', 'native.json'),
        (control_dir / 'native.json', 'native-controls.json'),
        (control_dir / 'large-performance.json', 'large-performance.json')]:
        shutil.copyfile(source, OUT / target)
    for name in ['actual-draft.md', 'actual-draft.docx', 'actual-drafts.png']:
        shutil.copyfile(native_dir / name, OUT / name)
    shutil.copyfile(control_dir / 'process-samples.json', OUT / 'process-samples.json')
    tests = log('1117-original-reader-regressions.log', 'rust-tests.log')
    actual = log('1117-original-reader-final-actual.log', 'actual-root-tests.log')
    for text in [tests, actual]:
        assert 'test result: FAILED' not in text and 'error: could not compile' not in text
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', tests)
    assert rows and all(int(row[1]) == 0 for row in rows)
    assert '2 passed; 0 failed' in actual
    assert 'Finished `dev` profile' in log('1117-original-reader-clippy.log', 'clippy.log')
    assert 'Finished `dev` profile' in log('1117-original-reader-native-build.log', 'native-build.log')
    assert log('1117-original-source-native.log', 'native-tests.log').count('PASS ') == 4
    for name, target in [
        ('1117-original-reader-native-tests.log', 'initial-one-MiB-cap-and-fixture-rejection.log'),
        ('1117-original-reader-native-fixed.log', 'initial-large-index-failure.log'),
        ('1117-original-reader-snapshot-tests.log', 'initial-snapshot-insufficient.log'),
        ('1117-original-reader-stage-trace.log', 'initial-stage-trace-failure.log'),
        ('1117-original-reader-index-trace.log', 'diagnostic-index-stopped.log'),
        ('1117-original-reader-index-fixed.log', 'first-document-index-success.log'),
        ('1117-original-reader-clippy-initial.log', 'initial-trace-style-clippy.log'),
    ]:
        log(name, target)
    write(OUT / 'diagnostic-stop.json', read(ROOT / '.local/1117-original-reader-index-trace-stop.json'))
    log('1117-original-source-checkbox-initial.log', 'initial-async-checkbox-check.log')
    write(OUT / 'initial-async-checkbox-check.json', read(ROOT / '.local/1117-original-source-checkbox-initial.json'))
    sources = [
        'crates/app-runtime/src/pi_originals.rs', 'crates/app-runtime/src/desktop_original_tests.rs',
        'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_import_index.rs', 'crates/app-runtime/src/desktop_imports.rs',
        'crates/app-runtime/src/schema.rs', 'crates/app-runtime/src/lib.rs',
        'crates/ingestion/src/contracts.rs', 'crates/ingestion/src/source_store.rs',
        'crates/ingestion/src/read_snapshot.rs', 'crates/ingestion/tests/source_store.rs',
        'crates/retrieval/src/fulltext.rs', 'crates/retrieval/src/semantic.rs',
        'crates/retrieval/tests/large_chunks.rs', 'crates/retrieval/tests/exact_term_migration.rs',
        'specs/agent/original-source-reader.md', 'specs/ingestion/scoped-read-snapshot.md',
        'specs/retrieval/original-large-text.md', 'evals/modules/AGT/original-source-native.cjs',
        'evals/modules/AGT/measure-original-reader.py',
        'tools/build/record-original-source.py',
    ]
    write(OUT / 'source-sha256.json', {path: sha(ROOT / path) for path in sources})
    write(OUT / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'task': 'AGT-004',
        'model': 'gpt-6.1-sol', 'actual_default_pi_codex_auth': True,
        'native_checks_passed': 4, 'actual_root_checks_passed': 2,
        'rust_checks_passed': sum(int(row[0]) for row in rows),
        'rust_normal_ignored': sum(int(row[2]) for row in rows),
        'rust_ignored_not_run': sum(int(row[2]) for row in rows) - 2,
        'strict_clippy_passed': True, 'binary_sha256': native['binary_sha256'],
        'single_model_task_ms': native['metrics']['task_ms'],
        'small_page_p95_ms': controls['read_p95_ms'],
        'large_native_import_ms': large['native_import_ms'], 'large_page_p95_ms': large['p95_ms'],
        'large_input_bytes': large['input_bytes'], 'large_parsed_chars': large['parsed_chars'],
        'peak_observed_native_tree_rss_bytes': process['peak_observed_tree_rss_bytes'],
        'peak_observed_native_tree_handles': process['peak_observed_tree_handles'],
        'observed_native_tree_pids_remaining': process['remaining_observed_pids'],
        'whole_card_accepted': False, 'MVP_complete': False,
        'limits': [
            'One MIT public work specification plus explicitly authored prefix, padding, and unconfirmed tail amount; no natural-work factuality score.',
            'Large input is the same public specification expanded with explicit Unicode performance padding; not a natural 2.28MB work corpus.',
            'Small native controls use the real Root/parser/RET/broker with zero model inference. Revision mutation is an explicit native fixture producer on real ING storage; production unbound publication remains denied.',
            'Large native tool timing includes ten first, ten middle, ten tail reads; full parsed representation is still decoded per page. No bounded database-read RSS or sustained desktop SLA is claimed.',
            'Actual model task uses configured Pi/pi-ai/Codex authentication and native auto_approve explicitly selected in the UI; not a per-file GUI approval test.',
            'Saved Markdown and DOCX are drafts, independently read with byte hashes and ZIP/XML text checks; no business adoption or completion.',
            'Initial cap/fixture/index failures and intentionally stopped index diagnostic remain separate from completed tests.',
            'Computer/browser actions, multi-unit document matrix, all mid-operation cancellation stages and high-impact permission matrix remain outside this accepted increment.',
            'File-only native harness configures parser and Pi; the screenshot has no window-reader runtime configured. Window evidence belongs to the preceding separate increment.',
        ],
    })
    OUT.rename(destination)
    OUT = destination
    print(json.dumps({'frozen': str(OUT.relative_to(ROOT)), 'native': 4, 'actual_root': 2,
        'rust': sum(int(row[0]) for row in rows), 'whole_card_accepted': False}))


if __name__ == '__main__':
    main()
