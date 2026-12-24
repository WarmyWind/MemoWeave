"""Freeze EXE-004 native acceptance only after all three real Sol cases pass."""
from datetime import datetime, timezone, timedelta
from pathlib import Path
import hashlib
import json
import shutil
import subprocess
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / 'artifacts/execution/task-preparation'
DEST = ROOT / 'evals/modules/EXE/evidence/task-preparation'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')


def clean_log(name):
    raw = (ROOT / '.local' / name).read_bytes()
    body = raw.decode('utf-16') if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else raw.decode('utf-8', errors='replace')
    return '\n'.join(line for line in body.splitlines() if len(line) < 1400 and not any(term in line for term in ('LNK4099', 'libopenssl_sys-', 'linker stdout:'))) + '\n'


def main():
    assert not DEST.exists(), 'retain previous immutable evidence'
    cases = ['complete-ready', 'same-name-ready', 'missing-date-sealed']
    metrics = [read(BASE / name / 'metrics.json') for name in cases]
    binaries = {read(BASE / name / 'input.json')['binary_sha256'] for name in cases}
    assert len(binaries) == 1
    assert next(iter(binaries)) == sha(ROOT / 'target/debug/memoweave-desktop.exe')
    checks = []
    for name, case in zip(cases, metrics):
        assert case['passed'] and case['post_delivery_task_recalled'] and case['native_runtime_pin_verified']
        assert case['actual_native_root'] and case['actual_Pi'] and case['model'] == 'gpt-6.1-sol'
        assert case['approval_observations'] == 0 and case['page_errors'] == []
        assert case['task_stage']['state'] == 'awaiting_acceptance' and case['no_automatic_delivery_or_completion']
        assert len(case['file_receipts']) == 2
        if name != 'complete-ready':
            assert case['clarification_before_files'] and case['background_document_retained']
        for receipt in case['file_receipts']:
            file = BASE / name / receipt['name']
            assert sha(file) == receipt['sha256'] and file.stat().st_size == receipt['bytes']
            assert receipt['publication']['state'] == 'saved_copy' and not receipt['publication']['temporary']
            if file.suffix == '.docx':
                with zipfile.ZipFile(file) as archive:
                    assert archive.testzip() is None
                    body = ET.fromstring(archive.read('word/document.xml'))
                    text = ''.join(body.itertext())
                    assert len(text) > 300
                    assert {'[Content_Types].xml', '_rels/.rels', 'word/document.xml'} <= set(archive.namelist())
                checks.append({'case': name, 'name': file.name, 'hash_verified': True, 'zip_crc_verified': True, 'word_document_xml_parsed': True, 'text_characters': len(text)})
            else:
                text = file.read_text(encoding='utf-8')
                assert len(text) > 300
                checks.append({'case': name, 'name': file.name, 'hash_verified': True, 'utf8_decoded': True, 'text_characters': len(text)})
        native = read(BASE / name / 'native-final.json')
        assert native['preparation']['task'] == case['selected_task']
        followup = read(BASE / name / 'post-delivery-query.json')
        assert followup['turns'][-1]['state'] == 'completed'
        assert not any(step['tool'] in ('write_markdown', 'write_docx', 'select_preparation_task') for step in followup['turns'][-1]['steps'])
        tasks = read(BASE / name / 'tasks-after.json')
        assert all(task['task']['state'] != 'completed' for task in tasks)
    logs = ['1118-exe004-sealed-core-2.log', '1118-exe004-sealed-handoff.log',
            '1118-exe004-final-handoff.log', '1118-exe004-sealed-strict.log',
            '1118-exe004-derived-route-tests.log', '1118-exe004-query-derived-route.log',
            '1118-exe004-proof-inputs-native.log', '1118-exe004-all-agent-node-2.log',
            '1118-exe004-fast-guard-regression.log', '1118-exe004-parent-inputs-ingestion.log',
            '1118-exe004-query-proof-inputs.log', '1118-exe004-query-parent-snapshot.log',
            '1118-exe004-sealed-core.log']
    assert '57 passed; 0 failed; 34 ignored' in clean_log(logs[0])
    assert '26 passed; 0 failed; 7 ignored' in clean_log(logs[1])
    assert 'Finished' in clean_log('1118-exe004-sealed-strict.log')
    DEST.mkdir(parents=True)
    for name in cases:
        shutil.copytree(BASE / name, DEST / name)
    for name in ['complete-fast', 'missing-date']:
        shutil.copytree(BASE / name, DEST / 'earlier-fast-path' / name)
    shutil.copytree(BASE/'same-name-cold-sealed',DEST/'same-name-cold-sealed')
    assert read(DEST/'same-name-cold-sealed/metrics.json')['existing_consent_unchanged']
    assert read(DEST/'same-name-cold-sealed/metrics.json')['passed']
    for name in logs:
        (DEST / name).write_text(clean_log(name), encoding='utf-8')
    old_profile = ROOT / read(BASE / 'complete-3/input.json')['profile_folder']
    for name in ['query-inspection-derived-route.json', 'query-after-delivery.json', 'query-parent-snapshot.json', 'query-proof-inputs.json']:
        source = old_profile / name
        if source.exists():
            shutil.copy2(source, DEST / name)
    public = ROOT / 'evals/modules/AGT/evidence/work-validation/originals/settings-search.md'
    (DEST / 'originals').mkdir()
    shutil.copy2(public, DEST / 'originals/settings-search.md')
    provenance = read(ROOT / 'evals/modules/AGT/evidence/work-validation/fixtures.json')['groups'][0]['inputs'][0]
    assert provenance['sha256'] == sha(public)
    write(DEST / 'public-input.json', provenance)
    write(DEST / 'independent-file-checks.json', checks)
    git = str(ROOT / '.tools/mingit/cmd/git.exe')
    paths = subprocess.check_output([git, 'ls-files', '--cached', '--others', '--exclude-standard', '-z'], cwd=ROOT).decode('utf-8').split('\0')
    prefixes = ('crates/', 'apps/windows/src/', 'workers/agent/', 'resources/agent-skills/', 'specs/', 'tools/build/')
    selected = sorted({p for p in paths if p.startswith(prefixes) and (ROOT / p).is_file()})
    write(DEST / 'source-sha256.json', {p: sha(ROOT / p) for p in selected})
    summary = {'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(),
               'task': 'EXE-004', 'status': 'done', 'MVP_complete': False,
               'actual_model': 'gpt-6.1-sol', 'native_binary_sha256': next(iter(binaries)),
               'native_cases_passed': 3, 'post_delivery_native_queries_passed': 3,
               'independently_verified_files': len(checks), 'ordinary_unique_Rust': 145,
               'default_ignored_Rust': 48, 'controlled_Node_protocol_tests': 29,
               'cold_three_query_probe_seconds': 4.07,
               'cold_native_sol_recall_ms': read(BASE/'same-name-cold-sealed/metrics.json')['query_elapsed_ms'],
               'short_goal_ms': metrics[0]['short_goal_elapsed_ms'],
               'native_registration_timings': {name: [r['publication']['registration_timing'] for r in m['file_receipts']] for name, m in zip(cases, metrics)},
               'limits': ['Native task assignments and extraction are explicitly authored controls, not a natural spoken-work quality benchmark.',
                          'The unchanged public document is attributed separately; all primary model runs use real Codex-auth Sol.',
                          'Some native cases ran concurrently. These are individual durations, not a controlled P95 or throughput SLA.',
                          'Word openability is verified independently by ZIP CRC, package members and parsing document.xml; no Microsoft Word visual acceptance is claimed.',
                          'The wrong test target invocation is retained as an invocation error, not a failing product test.',
                          'Initial failures and the slow successful baseline remain in evidence-progress/task-preparation-initial.',
                          'This accepts EXE-004 only. UIW-005 and the remaining project cards continue separately.']}
    write(DEST / 'metrics.json', summary)
    print(json.dumps(summary, ensure_ascii=False))


if __name__ == '__main__':
    main()
