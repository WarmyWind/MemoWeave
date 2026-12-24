"""Freeze actual MEM-006 quality checks and the native settings isolation fix."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
MEM = ROOT / 'evals/modules/MEM/evidence-progress/association-conflicts'
UI = ROOT / 'evals/modules/UIW/evidence-progress/settings-timeline-error'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(file):
    return json.loads(file.read_text(encoding='utf8'))


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


def log(name):
    return (ROOT / '.local' / name).read_text(encoding='utf8')


def rust(name, expected):
    content = log(name)
    results = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', content)
    assert results and sum(int(row[0]) for row in results) == expected
    assert all(int(row[1]) == 0 for row in results) and 'FAILED' not in content
    return content


def clean(name, output):
    output.write_text('\n'.join(line for line in log(name).splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf8')


def main():
    assert not MEM.exists() and not UI.exists(), 'Record a new increment; never replace frozen evidence.'
    quality_file = ROOT / 'artifacts/memory/association-observed.json'
    quality = read(quality_file)
    receipts = [row['receipt'] for row in quality['sources']]
    assert quality['complete'] and len(receipts) == 7
    assert quality['confirmed_budget'] == '1000.00' and quality['stale_conflicts'] == 1
    assert quality['related_public'] == 1 and quality['related_control'] == 2 and quality['ambiguous'] == 1
    assert quality['canonical_entities_unchanged'] == 3 and quality['cold_reopen_candidates_and_evidence'] == 33
    assert all(r['model'] == 'gpt-6.1-sol' and r['provider'] == 'openai_codex'
               and r['complete'] and r['input_chunks'] == r['processed_chunks'] == 1 for r in receipts)
    totals = {key: sum(row[key] for row in receipts) for key in
              ['facts', 'entity_mentions', 'conflicts', 'model_admissions', 'proposal_attempts',
               'rejected_proposals', 'processed_chunks', 'elapsed_ms']}
    assert totals['facts'] == 23 and totals['entity_mentions'] == 10 and totals['conflicts'] == 1
    r1_file = ROOT / 'artifacts/memory/run-only-observed.json'
    r1 = read(r1_file)
    assert r1['actual_default_root'] and r1['actual_local_parser'] and r1['temporary_document_parsed']
    assert r1['memory_entities_revisions_jobs_chunks_and_sources'] == r1['persistent_blob_files'] == 0
    assert r1['long_term_model_cannot_promote_run_only'] and r1['explicit_close_and_owner_drop_deny_cross_run_read']
    actual = rust('1116-memory-association-actual-cache-off.log', 2)
    rust('1116-memory-association-regression.log', 33)
    rust('1116-memory-association-mem-tests.log', 14)
    for name in ['1116-memory-association-clippy.log', '1116-memory-association-typecheck-final.log',
                 '1116-settings-alert-native-build.log']:
        assert 'Finished `dev` profile' in log(name)
    assert '# pass 19' in log('1116-pi-settings-node.log') and '# fail 0' in log('1116-pi-settings-node.log')
    assert 'built in' in log('1116-settings-alert-ui-build.log')
    assert sha(ROOT / '.vscode/settings.json') == sha(ROOT / '.local/1116-editor-settings.original.json')
    native = read(ROOT / 'artifacts/desktop/settings-alert/native.json')
    browser = read(ROOT / 'artifacts/desktop/settings-alert/browser.json')
    assert len(native['checks']) == len(browser['checks']) == 4
    assert all(row['passed'] for row in native['checks']) and not native['errors'] and not browser['page_errors']
    assert sha(ROOT / native['binary_file']) == native['binary_sha256']
    match = re.search(r'\((target\\debug\\deps\\memoweave_app_runtime-[a-f0-9]+\.exe)\)', actual)
    assert match, 'Actual executing Rust test binary is required.'
    test_binary = ROOT / match[1].replace('\\', '/')
    sources = ['crates/app-runtime/src/desktop_imported_memory_tests.rs',
               'crates/app-runtime/src/desktop_root.rs', 'crates/memory/src/imported.rs',
               'apps/windows/src/main.tsx', 'apps/windows/src/features/settings/LlmSettingsPane.tsx',
               'workers/agent/model-routing.mjs', 'tools/build/record-memory-association.py']
    manifest = {path: sha(ROOT / path) for path in sources}
    MEM.mkdir(parents=True)
    UI.mkdir(parents=True)
    shutil.copyfile(quality_file, MEM / 'actual-model.json')
    shutil.copyfile(r1_file, MEM / 'run-only.json')
    shutil.copyfile(ROOT / 'evals/modules/MEM/evidence-progress/association-preflight/public-inputs.json', MEM / 'public-inputs.json')
    test_source = (ROOT / sources[0]).read_text(encoding='utf8')
    controls = re.findall(r'\(\s*"([^"\n]+\.md)",\s*"([^"\n]+)",\s*\)', test_source)
    assert len(controls) == 4
    write(MEM / 'authored-inputs.json', [{'name': name, 'text': text,
          'sha256': hashlib.sha256(text.encode('utf8')).hexdigest(), 'authored': True} for name, text in controls])
    for name, destination in {
        '1116-memory-association-actual-cache-off.log': 'actual-root-tests.log',
        '1116-memory-association-regression.log': 'root-regression.log',
        '1116-memory-association-mem-tests.log': 'memory-contracts.log',
        '1116-memory-association-clippy.log': 'clippy.log',
        '1116-memory-association-typecheck-final.log': 'typecheck.log',
        '1116-memory-association-typecheck.log': 'initial-missing-import.log',
        '1116-memory-association-actual-retry.log': 'second-commit-exhaustion.log',
        '1116-pi-settings-node.log': 'pi-node-regression.log',
    }.items():
        clean(name, MEM / destination)
    for file in ['native.json', 'browser.json', 'native-timeline-failure.png',
                 'native-settings-isolated.png', 'timeline-failure.png', 'settings-isolated.png']:
        shutil.copyfile(ROOT / 'artifacts/desktop/settings-alert' / file, UI / file)
    for name, destination in {
        '1116-settings-alert-native.log': 'native-checks.log',
        '1116-settings-alert-browser-local-control.log': 'browser-checks.log',
        '1116-settings-alert-browser.log': 'first-display-control-failure.log',
        '1116-settings-alert-browser-fixed.log': 'second-display-control-failure.log',
        '1116-settings-alert-ui-build.log': 'ui-build.log',
        '1116-settings-alert-native-build.log': 'native-build.log',
    }.items():
        clean(name, UI / destination)
    for original, destination in [('1116-settings-alert-native.cjs', 'native-display-check.cjs'),
                                  ('1116-settings-alert-browser.cjs', 'browser-display-control.cjs')]:
        shutil.copyfile(ROOT / '.local' / original, UI / destination)
    recorded_at = datetime.now().astimezone().isoformat()
    metrics = {'recorded_at': recorded_at, 'task': 'MEM-006', 'actual_default_root': True,
               'model': 'gpt-6.1-sol', 'provider': 'openai_codex', 'public_work_documents': 3,
               'authored_source_controls': 4, 'totals': totals, 'unique_rust_checks_passed': 49,
               'root_normal_checks': 33, 'root_explicit_actual_checks': 2, 'mem_contract_checks': 14,
               'root_default_ignored': 7, 'new_default_ignored_explicitly_passed': 2,
               'pi_node_regressions_passed': 19, 'strict_clippy_passed': True,
               'related_public_links': 1, 'related_authored_links': 2, 'ambiguous_project_controls_unbound': 1,
               'conflicts_preserve_confirmed_head': 1, 'confirmed_budget': '1000.00',
               'canonical_entities_unchanged': 3, 'cold_reopen_candidates_and_evidence': 33,
               'run_only_persistent_content': 0, 'test_binary_sha256': sha(test_binary),
               'test_binary_file': test_binary.relative_to(ROOT).as_posix(),
               'workspace_settings_restored_byte_for_byte': True,
               'whole_mvp_complete': False,
               'limits': ['Fixed 3 public documents plus 4 authored controls; not general association accuracy.',
                          'Catalog and 1000.00 confirmed fact are explicit native/MEM controls, not natural work history.',
                          'Old draft mtime is deliberately 30 days earlier; not proof of business validity or adoption.',
                          '33 fact/mention revisions are unconfirmed; no canonical people/projects were created by the model.',
                          '15 model admissions are not a count of successful HTTP requests or total inference cost.',
                          '121720 ms sums seven organization receipts; excludes startup/parser/cold reopen and is not inference p95.',
                          'R1 checks actual parsing/scope/persistence, not a complete Agent attachment workflow.',
                          'Source snapshot/test binary and native GUI binary are distinct; native display check makes no model quality claim.']}
    write(MEM / 'metrics.json', metrics)
    write(UI / 'metrics.json', {'recorded_at': recorded_at, 'task': 'UIW-003',
          'native_checks': 4, 'browser_display_control_checks': 4,
          'binary_sha256': native['binary_sha256'], 'native_model_requests': 0,
          'ui_build_passed': True, 'native_build_passed': True,
          'full_event_detail_and_correction_card_accepted': False,
          'limits': ['One display isolation fix only; browser control uses substitute IPC.',
                     'Native check uses an empty dedicated real profile and actual policy withdrawal.',
                     'Archived display scripts originated under .local and require their original workspace-relative layout.']})
    for directory in [MEM, UI]:
        write(directory / 'source-sha256.json', manifest)
    print(json.dumps({'MEM-006': metrics, 'UIW-003_native_checks': 4}, ensure_ascii=False))


if __name__ == '__main__':
    main()
