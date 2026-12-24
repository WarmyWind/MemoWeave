"""Freeze AGT-004 V1-V3 acceptance and the UIW-013 attachment increment."""
from pathlib import Path
from datetime import datetime
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT/'evals/modules/AGT/evidence/session-documents'

def read(path): return json.loads(path.read_text(encoding='utf-8-sig'))
def sha(path):
    with path.open('rb') as stream: return hashlib.file_digest(stream, 'sha256').hexdigest()
def write(path, value): path.write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')

def main():
    assert not FINAL.exists(), 'Frozen evidence is immutable.'
    raw = ROOT/'artifacts/agent/session-documents'
    native = read(raw/'native.json')
    windows = read(ROOT/'artifacts/agent/selected-window/native.json')
    controls = read(ROOT/'artifacts/agent/window-controls/native.json')
    for value in [native, windows, controls]:
        assert len(value['checks']) == 8 and all(c['passed'] for c in value['checks']) and value['errors'] == []
        assert value.get('model', value.get('actual_model')) == 'gpt-6.1-sol'
        assert value['binary_sha256'] == sha(ROOT/native['binary_file']) == native['binary_sha256']
    assert native['actual_native_file_picker'] and native['actual_local_parser'] and native['actual_model_tasks'] == 1
    assert native['metrics']['final_UI_answer_and_notification_completed']
    assert native['metrics']['saved_event_visible_in_timeline_and_graph']
    assert sorted(d['units'] for d in native['metrics']['documents']) == [1, 3, 12]
    assert all(d['purpose'] == 'this_question' and d['gaps'] == 0 for d in native['metrics']['documents'])
    assert native['metrics']['turn']['state'] == 'completed' and len(native['metrics']['artifacts']) == 2
    for amount in ['853.67', '246.18', '395.42']:
        assert amount in native['metrics']['turn']['answer']
        assert any(amount in c['text'] for c in native['metrics']['turn']['citations'])
    for mode, count in [('request_approval', 3), ('auto_approve', 3), ('full_access', 0)]:
        actual = controls['metrics'][mode]
        assert actual['approvals'] == count and actual['actual_owned_file_deleted']
        assert actual['actual_submission']['body'] == 'PUBLIC_TEST_SUBMISSION'
    assert controls['metrics']['browser_second_HTTP_received']
    old = ROOT/'evals/modules/AGT/evidence-progress/pi-window-controls'
    pins = read(old/'source-sha256.json')
    for name in ['crates/agent-host/src/lib.rs', 'crates/app-runtime/src/pi_windows.rs', 'crates/app-runtime/src/pi_window_controls.rs', 'crates/app-runtime/src/desktop_control_tests.rs']:
        assert sha(ROOT/name) == pins[name], f'Historical scope proof changed: {name}'
    historical = read(old/'core-native.json')
    assert historical['actual_expiry_wait_ms'] >= 61000 and historical['expired_prepare_denied']
    initial = read(ROOT/'.local/1117-session-documents-initial-native/native.json')
    assert len(initial['checks']) == 8 and initial['errors'] == []
    processes = read(ROOT/'.local/1117-session-documents-processes.json')
    assert processes['matched_count'] == 0
    out = ROOT/'.local'/f'session-documents-freeze-{uuid.uuid4()}'
    out.mkdir()
    for name in ['native.json', 'fixtures.json', 'attached.png', 'actual-drafts.png', 'actual-md.md', 'actual-docx.docx']:
        shutil.copyfile(raw/name, out/name)
    write(out/'window-regression.json', windows)
    write(out/'controls-regression.json', controls)
    write(out/'historical-core-scope-and-expiry.json', historical)
    write(out/'initial-native.json', initial)
    shutil.copyfile(ROOT/'.local/1117-session-documents-initial-native/actual-drafts.png',out/'initial-early-notification.png')
    for name in ['actual-approval-request_approval.png', 'actual-approval-auto_approve.png', 'actual-unknown.png']:
        shutil.copyfile(ROOT/'artifacts/agent/window-controls'/name, out/name)
    write(out/'processes-after.json', processes)
    def log(name, target):
        text = (ROOT/'.local'/name).read_text(encoding='utf-8', errors='replace')
        lines = [s for s in text.splitlines() if len(s) < 2000 and not any(k in s for k in ['LNK4099', 'libopenssl_sys', 'linker stdout:'])]
        (out/target).write_text('\n'.join(lines)+'\n', encoding='utf-8')
        return text
    ordinary = log('1117-session-documents-root-tests.log','root-tests.log') + log('1117-session-documents-integration-tests.log','integration-tests.log')
    assert sum(int(n) for n in re.findall(r'test result: ok\. (\d+) passed', ordinary)) == 46
    assert sum(int(n) for n in re.findall(r'test result: ok\. \d+ passed; 0 failed; (\d+) ignored',ordinary)) == 24
    core = log('1117-session-documents-native-core-final.log','actual-core-tests.log')
    assert '1 passed; 0 failed' in core
    measured = json.loads(re.search(r'SESSION_DOCUMENT_METRICS (\{[^\n]+\})', core)[1])
    assert measured['run_only_content_tables_unchanged'] and measured['closed_and_model_changed_sources_denied'] and measured['read_samples'] == 30
    assert '1 passed; 0 failed' in log('1117-session-documents-original-core.log','original-reader-regression.log')
    for name, target, count in [('native-ui-final','native-tests.log',8),('window-regression','window-native-tests.log',8),('controls-regression','control-native-tests.log',8)]:
        assert log(f'1117-session-documents-{name}.log', target).count('PASS ') == count
    assert 'Finished `dev` profile' in log('1117-session-documents-clippy-final.log','clippy.log')
    assert 'Finished `dev` profile' in log('1117-session-documents-native-build-final.log','native-build.log')
    assert 'built in' in log('1117-session-documents-ui-build-final.log','frontend-build.log')
    assert not log('1117-session-documents-ui-types-final.log','frontend-types.log').strip()
    assert 'FAILED' in log('1117-session-documents-native-core.log','initial-lifecycle-metadata-assertion.log')
    log('1117-session-documents-clippy.log','initial-clippy.log')
    log('1117-session-documents-ui-initial.log','initial-native-tests.log')
    for artifact in native['metrics']['artifacts']:
        name = 'actual-md.md' if artifact['name'].endswith('.md') else 'actual-docx.docx'
        assert sha(out/name) == artifact['sha256']
    sources = [
        'crates/app-runtime/src/pi_documents.rs','crates/app-runtime/src/source_pages.rs',
        'crates/app-runtime/src/pi_originals.rs','crates/app-runtime/src/desktop_pi.rs','crates/app-runtime/src/desktop_imports.rs',
        'crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/desktop_document_tests.rs','crates/app-runtime/src/desktop_adapter.rs','crates/app-runtime/src/lib.rs',
        'crates/app-runtime/src/pi_windows.rs','crates/app-runtime/src/pi_window_controls.rs','crates/agent-host/src/lib.rs','crates/desktop-api/src/lib.rs',
        'apps/windows/src/bridge.ts','apps/windows/src/features/chat/BuiltinChatPane.tsx','apps/windows/src/features/chat/BuiltinDocuments.tsx','apps/windows/src/features/chat/BuiltinDocuments.css',
        'evals/modules/AGT/prepare-session-documents.py','evals/modules/AGT/session-documents-native.cjs','evals/modules/AGT/selected-window-native.cjs','evals/modules/AGT/window-controls-native.cjs',
        'specs/agent/session-documents.md','specs/agent/tool-broker.md','tools/build/record-session-documents.py',
    ]
    write(out/'source-sha256.json', {name:sha(ROOT/name) for name in sources})
    write(out/'metrics.json', {
        'recorded_at':datetime.now().astimezone().isoformat(),'task':'AGT-004','related_task':'UIW-013',
        'provider':'pi-ai/openai-codex','model':'gpt-6.1-sol','current_binary_sha256':native['binary_sha256'],
        'ordinary_unique_Rust_passed':46,'actual_Root_passed':2,'ordinary_ignored':24,'ignored_not_run':22,
        'native_unique_checks_passed':24,'native_workflows':['session documents','selected window','window controls'],
        'same_current_binary_for_all_native_workflows':True,'strict_clippy_all_targets':True,
        'source_reader_metrics':measured,'single_document_task_ms':native['metrics']['task_ms'],
        'historical_61_second_scope_test_reused_with_identical_guard_sources':True,
        'whole_card_accepted':True,'related_UIW_card_accepted':False,'MVP_complete':False,
        'limits':[
            'Three attachment formats are authored derivatives of a pinned real public FancyZones specification, including a three-page PDF and explicit Unicode and unconfirmed test amounts. They are not actual user budgets or a universal document-quality benchmark.',
            'The attachment workflow ran twice with the actual configured model, eight same scenarios per run, not sixteen distinct checks. The first answer and files were valid; its screenshot did not explicitly wait for the final notification. Final evidence waits for both answer and completed notification.',
            'Read p95 covers thirty first-page Core reads of one small real parsed representation, not sustained large-corpus retrieval, model inference, OCR/ASR or end-to-end task p95.',
            'Single import timing includes the native admission test path and local parsing. Full model task timings include network/model and tool latency.',
            'Only owned fixtures are controlled. Browser submissions use loopback HTTP, not a third-party destination; native action acknowledgement alone is not business verification.',
            'Current browser completion is supported by actual model/Core state and independent HTTP/page observations. Its existing early screenshot is not frozen as final UI completion evidence.',
            'Temporary-domain lifecycle metadata can advance storage memory_seq; plaintext input, parsed representations and retrieval documents do not become long-term content in memory-off tests.',
            'Temporary cleanup can remain pending after access is invalidated; the actual LIF sweeper retries. The checked idle cases completed cleanup, not all in-flight shutdown stages.',
            'R2 parse and durable activity publication are separate operations; interrupted publication recovery, strongly related background-task waiting paths, and full association UX remain UIW-013/ING integration work.',
            'AGT-004 acceptance covers its declared basic-tool and V1-V3 matrix. It does not accept common skills, all custom-drawn apps, the full desktop UX, external-agent tooling or the complete MVP.',
        ],
    })
    out.rename(FINAL)
    print(json.dumps({'frozen':FINAL.relative_to(ROOT).as_posix(),'ordinary_unique_Rust':46,'actual_Root':2,'native_unique_checks':24,'AGT_004_accepted':True,'MVP_complete':False}))

if __name__ == '__main__': main()
