"""Freeze ING-007, ING-008 and UND-006 from actual run reports, including failures."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
RAW = ROOT/'artifacts/import/configured-batch'
DESTINATIONS = {
    'ING-007': ROOT/'evals/modules/ING/evidence-progress/configured-100',
    'ING-008': ROOT/'evals/modules/ING/evidence-progress/version-completion',
    'UND-006': ROOT/'evals/modules/UND/evidence-progress/thirty-day-import',
}

def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def read(file):
    return json.loads(file.read_text(encoding='utf8'))

def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf8')

def counts(name):
    raw = (ROOT/'.local'/name).read_text(encoding='utf8')
    assert 'FAILED' not in raw
    values = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    assert values, name
    return [sum(int(row[i]) for row in values) for i in range(3)]

def report(file, checks):
    value = read(file)
    assert len(value['checks']) == checks and all(c['passed'] for c in value['checks'])
    assert not value['errors'] and sha(ROOT/value['binary_file']) == value['binary_sha256']
    return value

def clean_log(name, output):
    raw = (ROOT/'.local'/name).read_text(encoding='utf8')
    output.write_text('\n'.join(line for line in raw.splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:']))+'\n', encoding='utf8')

def stats(values):
    values = sorted(values)
    return {'samples': len(values), 'p50': values[(len(values)+1)//2-1],
            'p95': values[(len(values)*95+99)//100-1], 'max': values[-1]}

def freeze(card, metrics, files, photos, logs, sources):
    output = DESTINATIONS[card]
    output.mkdir(parents=True)
    for source, name in files:
        shutil.copyfile(ROOT/source, output/name)
    for source in photos:
        shutil.copyfile(ROOT/source, output/Path(source).name)
    for source in logs:
        clean_log(source, output/source)
    metrics.update(recorded_at=datetime.now().astimezone().isoformat(), card=card,
                   card_acceptance='Implemented and self-reviewed by Codex; V1 V2 V3 only.', MVP_complete=False)
    metrics['screenshots_reviewed'] = [Path(p).name for p in photos]
    write(output/'source-sha256.json', {file: sha(ROOT/file) for file in sources})
    write(output/'metrics.json', metrics)
    print(json.dumps({k:v for k,v in metrics.items() if k not in ['screenshots_reviewed','limits']}, ensure_ascii=False))

def main():
    assert all(not p.exists() for p in DESTINATIONS.values()), 'Frozen evidence exists; use new output directories.'
    for relative in re.findall(r"['\"]((?:crates|specs|evals|tools)/[^'\"]+\.(?:rs|md|cjs|py))['\"]", Path(__file__).read_text(encoding='utf8')):
        assert (ROOT/relative).is_file(), relative
    native = report(RAW/'native.json', 9)
    recovery = report(RAW/'recovery-native.json', 3)
    withdrawal = read(RAW/'withdrawal-ui.json')
    wps = report(ROOT/'artifacts/desktop/wps-versions-native.json', 4)
    versions = report(ROOT/'artifacts/desktop/codex-oauth-native.json', 11)
    activity = read(ROOT/'artifacts/import/thirty-day-activity.json')
    n = native['metrics']
    assert len(n['read_final']['items']) == 100
    assert sum(i['state']=='parsed' for i in n['read_final']['items']) == 99
    assert n['parsed_before_kill'] == n['acknowledged_parse_preserved'] == 20
    assert n['concurrent_chat']['answer'].strip() == '42' and n['concurrent_chat']['remaining_files'] > 0
    assert len(n['memory_final']) == 99 and all(j['state']=='completed' and j['result']['complete']
        and j['result']['model']=='gpt-6.1-sol' and j['result']['provider']=='openai_codex' for j in n['memory_final'])
    assert n['cold_completed_receipts_unchanged'] == 20 and len(n['resume_success_before_retry']) == 86
    final = {j['item']:j for j in n['memory_final']}
    for old in n['resume_success_before_retry']:
        assert final[old['item']] == old
    for old in n['memory_before_kill']:
        if old['state']=='completed': assert final[old['item']] == old
    image_item = next(i['id'] for i in n['read_final']['items'] if i.get('metadata',{}).get('name')=='z-public-image.png')
    image = final[image_item]
    assert image['result']['reused_chunks'] == 8 and image['result']['processed_chunks'] == 16
    assert n['final_memory_off'] and n['cancelled_memory'][0]['state']=='cancelled'
    assert withdrawal['passed'] and withdrawal['actual_cold_reopen'] and withdrawal['visible_closed_label']
    assert withdrawal['source_report_sha256'] == sha(RAW/'native.json')
    assert all(j['attempt']==3 and j['state']=='completed' for j in recovery['metrics']['after_native_retry'])
    assert versions['actual_model']=='gpt-6.1-sol' and not versions['actual_local_qwen']
    assert wps['metrics']['all_visible_history_unknown'] and not wps['metrics']['actual_microsoft_word_editor']
    assert activity['historical_mtime_dates']==30 and activity['logical_actions']==1
    regular = counts('1116-batch-configured-regular-tests.log')
    cold = counts('1116-batch-configured-current-cold.log')
    assert regular == [17,0,2] and cold == [2,0,0]
    assert counts('1116-batch-configured-valid-model-control-fixed.log') == [1,0,0]
    assert counts('1116-batch-configured-load-model-control.log') == [1,0,0]
    assert counts('1116-thirty-day-activity-all-tests.log') == [3,0,0]
    assert counts('1116-ing-version-final-rust-env-fixed.log') == [14,0,0]
    shared = ['crates/app-runtime/src/imported_memory.rs', 'crates/app-runtime/src/desktop_import_memory.rs',
        'crates/app-runtime/tests/imported_memory_model.rs', 'specs/memory/import-background.md',
        'tools/build/record-import-completion.py']
    successful_log = ROOT/'.local/1116-import-completion-final-clippy.log'
    assert 'Finished `dev` profile' in successful_log.read_text(encoding='utf8')
    main_files = [('artifacts/import/configured-batch/'+name,name) for name in ['native.json','recovery-native.json','withdrawal-ui.json']]
    for name in ['first-retry-state-race','second-valid-model-background-failure','third-upstream-request-failure',
                 'fourth-bad-pdf-retry-race','fifth-resume-controller-failure']:
        for extension in ['json','png']:
            main_files.append(('artifacts/import/configured-batch/'+name+'.'+extension,name+'.'+extension))
    main_files += [(name,Path(name).name) for name in ['artifacts/memory/load-text-model.json',
        'artifacts/memory/configured-import-observed.json','artifacts/import/hundred-source-cold.json'] if (ROOT/name).exists()]
    main_logs = ['1116-batch-configured-regular-tests.log','1116-batch-configured-current-cold.log',
        '1116-batch-configured-valid-model-control-fixed.log','1116-batch-configured-load-model-control.log',
        '1116-batch-boundary-native-build.log','1116-batch-configured-native.log',
        '1116-batch-configured-retry-synced-native.log','1116-batch-configured-boundary-native.log',
        '1116-batch-configured-same-profile-resume.log','1116-batch-configured-final-native.log',
        '1116-batch-configured-final-complete-native.log','1116-batch-old-failures-native-retry.log',
        '1116-batch-withdrawal-ui.log','1116-import-completion-final-clippy.log']
    photos = ['concurrent-chat','parsed-waiting-consent','actual-model-failure','memory-before-restart',
        '99-memory-complete','old-failures-recovered','cancelled-memory','withdrawn-cold-confirmed']
    freeze('ING-007', {
        'native_main_scenarios':9,'old_failure_recovery_checks':3,'closed_ui_reopen_checks':1,
        'rust_regular':regular,'rust_cold_explicit':cold,'actual_model_controls':2,'unique_rust_passed':21,
        'default_ignored_explicitly_passed':2,'binary_sha256':native['binary_sha256'],
        'public_files':5,'authored_load_files':94,'authored_invalid_pdf':1,'parsed':99,'read_failed':1,
        'memory_completed':99,'memory_original_total':100,'model':'gpt-6.1-sol',
        'concurrent_chat':n['concurrent_chat'],'parse_acknowledged_before_restart':20,
        'model_receipts_before_restart_preserved':20,'receipts_before_manual_retry_preserved':86,
        'image_input_chunks':16,'image_reused_chunks':8,'actual_root_restarts_in_main_flow':native['actual_process_tree_restarts'],
        'status_during_read_ms':n['status_during_read_ms'],'memory_99_progress_ms':n['memory_99_progress_ms'],
        'successful_job_elapsed_ms':stats([j['result']['elapsed_ms'] for j in n['memory_final']]),
        'input_chunks':sum(j['result']['input_chunks'] for j in n['memory_final']),
        'same_binary_same_profile_resume':True,'additional_failed_task_retries':[j['attempt'] for j in recovery['metrics']['after_native_retry']],
        'limits':[
            '94 authored records are load controls, not semantic ground truth; 99 completions do not prove general memory quality.',
            'Real local OCR/ASR consumes a public workflow diagram and 2.9-second public audio, not natural live capture.',
            'Initial valid-model failures and one admitted image request failure are preserved; exact upstream cause is unproven.',
            'Successful recovery includes explicit native retries and same-profile controller continuations. Earlier passed scenarios count once, not fresh reruns.',
            'Two earlier failed jobs recovered on their third native attempt; the image job reused eight validated chunks.',
            'Bad-PDF snapshot race and an uninitialized resumed controller variable were fixed in the harness, with original failures retained.',
            'Withdrawal photo during applying is historical; accepted closed photo comes from an actual cold reopen with memory off.',
            'State/read IPC and per-source successful-job durations are debug observations, not inference-only latency, total elapsed cost or release SLA.',
            'Independent local legacy assignment extraction remains unconfigured in this flow and is not counted as completed memory.',
            'Settings-page stale timeline alert is tracked in UIW-003; the UI remains usable but is not accepted as defect-free.',
            'No credentials, runtime profiles, model weights or raw corpus binaries are archived.',
        ]}, main_files, ['artifacts/import/configured-batch/'+name+'.png' for name in photos], main_logs,
        shared+['evals/modules/ING/batch-configured-native.cjs','evals/modules/ING/retry-failed-native.cjs',
            'evals/modules/ING/batch-withdrawal-ui.cjs','crates/app-runtime/tests/desktop_batches.rs',
            'specs/ingestion/background-batches.md'])
    freeze('ING-008', {
        'rust_passed':14,'rust_ignored':0,'actual_wps_native_checks':4,'configured_pi_native_checks':11,
        'binary_sha256':versions['binary_sha256'],'model':'gpt-6.1-sol',
        'actual_wps_exports_used':True,'microsoft_word_editor_tested':False,
        'forced_import_questions':versions['metrics']['forced_import_questions'],
        'selected_answer':versions['metrics']['selected_answer'],
        'limits':['Five WPS exports contain authored controls; they are genuine existing editor-produced files, not new Word editing in this run.',
            'Package history remains unknown; filename/mtime strength is not adoption evidence.',
            'Small controlled version selection is not general factuality. Prior Qwen runs are not the configured-model acceptance baseline.']},
        [('artifacts/desktop/wps-versions-native.json','wps-native.json'),
         ('artifacts/desktop/codex-oauth-native.json','configured-model-native.json')],
        ['artifacts/desktop/'+name+'.png' for name in ['wps-versions-candidates','wps-versions-history','codex-oauth-pending','codex-oauth-selected']],
        ['1116-ing-version-final-rust-env-fixed.log','1116-ing-final-wps-native.log','1116-ing-version-configured-native.log',
         '1116-ing-version-final-rust.log','1116-import-completion-final-clippy.log'],
        shared+['crates/ingestion/src/document_versions.rs','crates/ingestion/src/document_version_rules.rs',
            'crates/app-runtime/tests/desktop_versions.rs','crates/app-runtime/tests/desktop_wps_versions.rs',
            'evals/modules/UIW/wps-versions-native.cjs','evals/modules/UIW/codex-oauth-native.cjs',
            'specs/ingestion/version-families.md'])
    freeze('UND-006', {
        'rust_passed':3,'rust_ignored':0,'actual_root':True,'actual_native_parser':True,
        'authored_historical_files':30,'historical_mtime_dates':30,'mtime_span_days':29,'invalid_pdf':1,
        'logical_actions':1,'calendar_records':1,'old_days_empty':30,'parse_counts':activity['parse_counts'],
        'after_one_delete_visible_sources':30,'after_one_delete_graph_nodes':31,'after_one_delete_graph_edges':30,
        'model_invoked':False,'limits':['Historical file mtimes are deliberately assigned controls, not natural historical user work or inferred business dates.',
            'Business occurrence stays unknown; actual native Root and parser perform the reconciliation.',
            'The first compile used unsupported BatchItem equality; full serialized snapshots preserve the intended check.',
            'System capture, general business understanding and complete MVP remain separate.']},
        [('artifacts/import/thirty-day-activity.json','thirty-day.json')],[],
        ['1116-thirty-day-activity.log','1116-thirty-day-activity-fixed.log',
         '1116-thirty-day-activity-all-tests.log','1116-import-completion-final-clippy.log'],
        shared+['crates/app-runtime/tests/desktop_import_activity.rs','crates/app-runtime/tests/cases/thirty_day_import_activity.rs',
            'crates/app-runtime/src/desktop_import_activity.rs','specs/ingestion/import-activities.md'])

if __name__ == '__main__':
    main()
