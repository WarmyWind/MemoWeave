"""Freeze genuine configured Pi -> MEM evidence; no fabricated model answers."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/MEM/evidence-progress/configured-import'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def clean_log(source, target):
    text = (ROOT / source).read_text(encoding='utf8')
    lines = [line for line in text.splitlines() if not any(word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])]
    (OUT / target).write_text('\n'.join(lines) + '\n', encoding='utf8')


def main():
    if OUT.exists():
        raise SystemExit('Frozen configured extraction evidence exists; use a new directory.')
    actual = json.loads((ROOT / 'artifacts/memory/configured-import.json').read_text(encoding='utf8'))
    assert actual['actual_agent'] == 'builtin_pi' and actual['actual_pi_ai']
    assert actual['provider'] == 'openai_codex' and actual['model'] == 'gpt-6.1-sol'
    assert actual['public_documents'] == 1 and actual['authored_controls'] == 1
    assert actual['unconsented_request_denied'] and actual['literal_budget_200_verified']
    assert actual['canonical_entities_created'] == 0 and actual['all_candidates_unconfirmed']
    assert actual['cold_read_matches'] and actual['source_delete_denies']
    assert not actual['default_background_integrated'] and not actual['whole_card_accepted']
    assert len(actual['receipts']) == 2 and all(r['complete'] and r['processed_chunks'] == r['input_chunks'] for r in actual['receipts'])
    regression = (ROOT / '.local/1116-memory-core-final.log').read_text(encoding='utf8')
    totals = [sum(int(r[i]) for r in re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', regression)) for i in range(3)]
    assert totals == [47, 0, 1] and 'FAILED' not in regression
    assert 'test result: ok. 1 passed; 0 failed; 0 ignored' in (ROOT / '.local/1116-configured-memory-repair.log').read_text(encoding='utf8')
    clippy = (ROOT / '.local/1116-import-memory-clippy.log').read_text(encoding='utf8')
    assert 'Finished `dev` profile' in clippy and 'error:' not in clippy
    OUT.mkdir(parents=True)
    shutil.copyfile(ROOT / 'artifacts/memory/configured-import.json', OUT / 'actual.json')
    for source, target in [
        ('.local/1116-memory-core-final.log', 'core-tests.log'),
        ('.local/1116-configured-memory-repair.log', 'actual-model-test.log'),
        ('.local/1116-configured-memory-diagnose-runtime.log', 'initial-quote-rejection.log'),
        ('.local/1116-configured-memory-field-name-assertion.log', 'initial-field-name-assertion.log'),
        ('.local/1116-memory-import-tests.log', 'initial-core-failures.log'),
        ('.local/1116-import-memory-clippy.log', 'clippy.log'),
    ]:
        clean_log(source, target)
    files = ['crates/memory/src/imported.rs', 'crates/memory/src/proposal_gate.rs', 'crates/memory/src/conflicts.rs',
             'crates/memory/src/repository.rs', 'crates/memory/src/lifecycle_cleanup.rs', 'crates/memory/src/lib.rs',
             'crates/memory/tests/imported.rs', 'crates/agent-host/src/lib.rs', 'crates/agent-host/tests/broker.rs',
             'crates/app-runtime/src/imported_memory.rs', 'crates/app-runtime/src/desktop_root.rs',
             'crates/app-runtime/src/desktop_pi.rs', 'crates/app-runtime/src/lib.rs',
             'crates/app-runtime/tests/imported_memory_model.rs', 'tools/build/record-configured-import-memory.py']
    (OUT / 'source-sha256.json').write_text(json.dumps({p: sha(ROOT / p) for p in files}, indent=2) + '\n', encoding='utf8')
    metrics = {'recorded_at': datetime.now().astimezone().isoformat(), 'core_tests_passed': 47, 'default_ignored': 1,
               'actual_configured_model_tests_passed': 1, 'actual_model': actual['model'], 'actual_provider': actual['provider'],
               'receipts': actual['receipts'], 'candidate_count': len(actual['candidates']),
               'public_documents': 1, 'authored_controls': 1, 'literal_budget_200_verified': True,
               'canonical_entities_created': 0, 'cold_read_matches': True, 'source_delete_denies': True,
               'initial_model_quote_rejection_retained': True, 'initial_core_failures_retained': True,
               'initial_test_field_contract_mismatch_retained': True,
               'whole_card_accepted': False, 'MVP_complete': False,
               'limits': ['Two documents, not model quality coverage or inference p95.',
                          'Trusted explicit Root operation; default durable background/UI integration remains.',
                          'Canonical entity creation/merging and final adoption are not inferred.']}
    (OUT / 'metrics.json').write_text(json.dumps(metrics, indent=2) + '\n', encoding='utf8')
    print(json.dumps({k: v for k, v in metrics.items() if k != 'receipts'}))


if __name__ == '__main__':
    main()
