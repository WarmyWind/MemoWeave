"""Freeze actual native related-content and three-modality evidence once."""
from datetime import datetime
import hashlib
import json
from pathlib import Path
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/UIW/evidence/related-content-three-modal'


def read(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def write(p, v):
    p.write_text(json.dumps(v, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')


def main():
    assert not FINAL.exists(), 'Frozen evidence must not be overwritten.'
    native_dir = ROOT / 'artifacts/uiw/three-modal'
    scope_dir = ROOT / 'artifacts/uiw/question-scope'
    native, scope = read(native_dir / 'native.json'), read(scope_dir / 'native.json')
    for result in [native, scope]:
        assert len(result['checks']) == 7 and all(c['passed'] for c in result['checks'])
        assert not result['errors'] and result['actual_default_Root']
        assert result['provider'] == 'pi-ai/openai-codex' and result['model'] == 'gpt-6.1-sol'
        assert result['binary_sha256'] == sha(ROOT / result['binary_file']) == sha(ROOT / 'target/debug/memoweave-desktop.exe')
    assert native['binary_sha256'] == scope['binary_sha256']
    m, s = native['metrics'], scope['metrics']
    assert len(m['OLE']) == 2 and all(o['actual_windows_OLE_CF_HDROP'] and o['effect'] == 'Copy' and o['files'] == 3 for o in m['OLE'])
    assert m['timeline_explicit_refresh'] and m['memory_revocation']
    assert m['R1_removed_audio_cleared_old_answer']
    assert len(m['R1_documents']) == len(m['R2_documents']) == len(m['R2_batches']) == 3
    for key in ['R1_documents', 'R2_documents']:
        assert all(d['units'] > 0 for d in m[key])
    for key in ['R1_turn', 'R2_turn']:
        turn = m[key]
        assert turn['state'] == 'completed'
        assert all(any(i['name'] in c['label'] for c in turn['citations']) for i in m['input_manifest'])
    assert m['ordinary_after_revoke']['state'] == 'completed'
    assert m['ordinary_after_revoke']['tool_calls'] == 0 and not m['ordinary_after_revoke']['citations']
    assert {d['source_kind'] for detail in m['details'] for d in detail['sources']} == {'imported_document', 'imported_audio', 'imported_image'}
    assert s['quoted_turn']['id'] == s['project_turn']['id'] == s['general_turn']['id']
    assert [s[k]['query_scope']['revision'] for k in ['quoted_turn', 'project_turn', 'general_turn']] == [1, 2, 3]
    assert '723.17' in s['quoted_turn']['answer'] and '826.42' in s['project_turn']['answer']
    assert '723.17' not in s['project_turn']['answer']
    assert not any(v in s['general_turn']['answer'] for v in ['723.17', '826.42']) and not s['general_turn']['citations']
    reopened = read(native_dir / 'actual-root-reopen.json')
    assert len(reopened['verified_originals']) == 3 and reopened['denied_before_explicit_memory_enable_and_after_disable']
    faults = read(ROOT / 'artifacts/related-content/actual-faults.json')
    assert faults['actual_default_Root'] and faults['actual_AppContainer_jobs'] and faults['actual_configured_model'] == 'gpt-6.1-sol'
    assert faults['actual_native_deadline_ms'] >= 180000 and faults['exports_created'] == 0
    assert '625.37' in faults['work_turn']['answer'] and '888.73' not in faults['work_turn']['answer']
    assert faults['work_turn']['state'] == 'completed'
    assert len(faults['mixed_ready_running_snapshot']['ready']) == len(faults['mixed_ready_running_snapshot']['processing']) == 1
    busy = read(ROOT / 'artifacts/related-content/actual-busy-retry.json')
    assert busy['initial_error'] == 'import_busy' and busy['same_policy_and_model_consent'] and busy['replay_denied']
    wait = read(ROOT / 'artifacts/uiw/processing-core.json')
    assert wait['actual_native_wait_ms'] >= 65000 and wait['main_process_absent_during_wait']
    assert wait['deleting_source_clears_old_metadata_and_answer'] and wait['ordinary_chat_without_processing_metadata_disclosure']
    process = read(ROOT / '.local/1117-related-provider-processes.json')
    assert process['matched_count'] == 0
    review = read(ROOT / '.local/1117-related-provider-visual-review.json')
    assert all(sha(ROOT / p) == digest for p, digest in review['reviewed_images'].items())
    assert len(review['reviewed_images']) >= 8
    stage = ROOT / '.local' / ('related-content-freeze-' + str(uuid.uuid4()))
    stage.mkdir()
    for name, source in [('three-modal', native_dir), ('question-scope', scope_dir)]:
        (stage / name).mkdir()
        for p in source.iterdir():
            if p.suffix in ['.json', '.png']:
                shutil.copyfile(p, stage / name / p.name)
    for name, value in [('actual-faults.json', faults), ('actual-busy-retry.json', busy), ('actual-wait-regression.json', wait), ('processes-after.json', process), ('visual-review.json', review)]:
        write(stage / name, value)
    shutil.copyfile(ROOT / '.local/1117-three-modal-executed.cjs', stage / 'executed-three-modal-native.cjs')
    write(stage / 'verified-per-source-units.json', {key: [{'name': d['name'], 'units': d['units'], 'gaps': d['gaps']} for d in m[key]] for key in ['R1_documents', 'R2_documents']})

    def log(source, target):
        text = (ROOT / '.local' / source).read_text(encoding='utf-8', errors='replace')
        (stage / target).write_text('\n'.join(l for l in text.splitlines() if len(l) < 2000 and not any(k in l for k in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])) + '\n', encoding='utf-8')
        return text

    ordinary = []
    for source, target in [('1117-related-provider-root-final.log', 'root-tests.log'), ('1117-related-provider-agent-final.log', 'agent-tests.log'), ('1117-related-provider-consumers-final.log', 'consumer-tests.log'), ('1117-related-provider-structured-all.log', 'retrieval-tests.log')]:
        ordinary += re.findall(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored', log(source, target))
    assert sum(int(n) for n, _ in ordinary) == 86 and sum(int(n) for _, n in ordinary) == 28
    for source, target in [('1117-related-provider-real-faults-status.log', 'actual-fault-tests.log'), ('1117-related-provider-busy-retry.log', 'actual-busy-tests.log'), ('1117-related-provider-wait-regression.log', 'actual-wait-tests.log'), ('1117-three-modal-root-reopen.log', 'actual-reopen-tests.log')]:
        assert '1 passed; 0 failed' in log(source, target)
    assert log('1117-three-modal-native-4.log', 'native-three-modal-tests.log').count('PASS ') == 7
    assert log('1117-related-provider-scope-native.log', 'native-scope-tests.log').count('PASS ') == 7
    assert 'Finished `dev` profile' in log('1117-related-provider-clippy-final.log', 'clippy.log')
    assert 'Finished `dev` profile' in log('1117-related-provider-native-build.log', 'native-build.log')
    assert not log('1117-related-provider-types-final.log', 'typescript.log').strip()
    assert 'built in' in log('1117-related-provider-vite.log', 'vite.log')
    for name in ['boundaries', 'schemas']:
        log('1117-related-provider-' + name + '.log', name + '.log')
    log('1117-related-provider-plan-progress.log', 'plan-before-acceptance.log')
    for label, source in [('direct-native-settings-harness', '1117-three-modal-first-observation'), ('async-consent-harness', '1117-three-modal-consent-lag'), ('stale-timeline-harness', '1117-three-modal-stale-timeline')]:
        destination = stage / ('initial-' + label)
        destination.mkdir()
        for name in ['native.json', 'failure.png']:
            shutil.copyfile(ROOT / '.local' / source / name, destination / name)
    shutil.copyfile(ROOT / '.local/1117-related-faults-initial-status-not-forwarded.json', stage / 'initial-status-not-forwarded.json')
    log('1117-related-provider-real-faults.log', 'initial-batch-admission-busy.log')
    sources = [
        'crates/retrieval/src/related_content.rs', 'crates/retrieval/src/lib.rs', 'crates/retrieval/tests/cases/related_content.rs',
        'crates/app-runtime/src/processing_imports.rs', 'crates/app-runtime/src/pi_processing.rs', 'crates/app-runtime/src/pi_query.rs',
        'crates/app-runtime/src/pi_versions.rs', 'crates/app-runtime/src/pi_versions_tests.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/pi_documents.rs', 'crates/app-runtime/src/desktop_root.rs',
        'crates/app-runtime/src/desktop_related_fault_tests.rs', 'crates/app-runtime/src/desktop_document_busy_tests.rs',
        'crates/app-runtime/src/desktop_three_modal_reopen_tests.rs', 'crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts', 'apps/windows/src/features/chat/BuiltinDocuments.tsx', 'apps/windows/src/features/chat/BuiltinProcessing.tsx',
        'evals/modules/UIW/native-session-harness.cjs', 'evals/modules/UIW/three-modal-native.cjs', 'evals/modules/UIW/question-scope-native.cjs',
        'specs/retrieval/related-content.md', 'tools/build/record-related-content.py',
    ]
    write(stage / 'source-sha256.json', {p: sha(ROOT / p) for p in sources})
    write(stage / 'metrics.json', {
        'recorded_at': datetime.now().astimezone().isoformat(), 'tasks': ['RET-006', 'UIW-013'],
        'ordinary_unique_Rust_passed': 86, 'ordinary_ignored': 28, 'actual_Root_unique_passed': 4,
        'ignored_not_run_in_this_increment': 24, 'actual_native_three_modal_checks': 7, 'actual_native_scope_checks': 7,
        'native_model': 'gpt-6.1-sol', 'provider': 'pi-ai/openai-codex', 'binary_sha256': native['binary_sha256'],
        'visual_review_before_freeze': True, 'MVP_complete': False,
        'limits': [
            'The genuine AISHELL-4 clip is short; it does not establish long-meeting ASR quality, user identity, multi-speaker accuracy or cross-day speaker recognition. OCR quotes preserve observed mistakes.',
            'The public FancyZones document and captured LibreOffice screen are real; the screenshot contains an explicitly authored fictional task overlay. File mtimes are simulated historical input metadata, not original occurrence times or work-completion evidence.',
            'The executed actor mistakenly used the last UUID-sorted document for its redundant per-adoption unit fields. Raw results remain unchanged; verified-per-source-units.json derives exact named counts from native complete snapshots. Future actor code selects by name. Adoption durations are single observations, not p95, throughput or a large-memory performance benchmark.',
            'The 65-second parser hold and actual 180-second deadline use owned real parser processes under controlled faults. They establish wait/deadline/cancellation behavior, not natural production latency. The first weaker model-status answer and admission-contention failure are retained.',
            'Explicit project/task association uses real MEM/TSK records with controlled upstream ground truth. Native actual-model scope queries and a real version-family counterexample verify admission; they do not prove automatic project-inference quality or complete semantic recall. Query-vector generation is still absent in the current default Pi Hybrid path.',
            'Timeline navigation retains a bounded snapshot; the actor clicks the genuine refresh control before asserting imported events. Initial direct-native settings and asynchronous checkbox harness errors, and the stale-snapshot observation, are retained.',
            'Cold reopening verifies exact retained originals and denial before enabling and after disabling memory through public policy actions. R1 persistence properties additionally depend on the actual temporary-source gate/RAM cleanup test and no-long-term-batch native observations; this is not complete physical-erasure or LIF-003 acceptance.',
            'The final production executable predates the new cfg(test)-only reopen module; its GUI paths are unchanged. This increment does not accept AGT-006 three-workgroup/ten-task performance, long-term device endurance or the full MVP.'
        ]
    })
    FINAL.parent.mkdir(parents=True, exist_ok=True)
    stage.rename(FINAL)
    print(json.dumps({'frozen': FINAL.relative_to(ROOT).as_posix(), 'ordinary_Rust': 86, 'actual_Root': 4, 'native_checks': 14, 'MVP_complete': False}))


if __name__ == '__main__':
    main()
