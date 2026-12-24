"""Freeze NTF-003 current native producers, explicit Root checks and honest limits."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import re
import shutil
import uuid

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/NTF/evidence-progress/producer-integration'


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def read(file):
    return json.loads((ROOT / file).read_text(encoding='utf8'))


def write(file, value):
    file.write_text(json.dumps(value, ensure_ascii=False, indent=2)+'\n', encoding='utf8')


def counts(file):
    raw = (ROOT/file).read_text(encoding='utf8')
    assert 'FAILED' not in raw
    rows = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', raw)
    assert rows, file
    return [sum(int(row[i]) for row in rows) for i in range(3)]


def clean_log(source, target):
    raw = (ROOT/source).read_text(encoding='utf8')
    target.write_text('\n'.join(line for line in raw.splitlines() if not any(
        word in line for word in ['LNK4099', 'libopenssl_sys', 'linker stdout:']))+'\n', encoding='utf8')


def main():
    assert not OUT.exists(), 'Evidence already frozen; use a new directory.'
    native = read('artifacts/notifications/native.json')
    capture = read('artifacts/notifications/actual-capture.json')
    proxy = read('artifacts/notifications/actual-proxy-agent.json')
    cancel = read('artifacts/import/desktop-import-cancel.json')
    chat = read('artifacts/desktop/default-chat.json')
    assert len(native['checks']) == 11 and all(c['passed'] for c in native['checks'])
    assert not native['errors'] and native['actual_default_root'] and native['actual_pi_ai']
    assert native['actual_local_asr'] and native['actual_public_media']
    m = native['metrics']
    assert not m.get('resumed_from'), 'Final acceptance must be a fresh run.'
    assert m['actual_model']['provider'] == 'openai_codex'
    assert m['actual_model']['model'] == native['actual_model'] == 'gpt-6.1-sol'
    assert (m['import_partial']['completed'], m['import_partial']['total']) == (3, 3)
    assert (m['memory_partial']['completed'], m['memory_partial']['total']) == (2, 3)
    assert all(m[key]['state'] == 'partial_failure' for key in ['import_partial', 'memory_partial'])
    assert all(row['result']['provider'] == 'openai_codex' and row['result']['model'] == 'gpt-6.1-sol'
               for row in m['memory_jobs'])
    assert m['transcription_completed']['state'] == 'completed'
    unit = m['actual_audio_detail']['sources'][0]['units'][0]
    assert unit['text'] == '看别的还有什么建议吗'
    assert (unit['start_ms'], unit['end_ms']) == (220, 2724)
    assert m['transcription_cancelled']['state'] == 'cancelled'
    assert all(row['state'] not in ['queued', 'running', 'cancelling'] for row in m['after_withdrawal']['items'])
    assert all(m[key]['state'] == 'failed' and m[key]['action'] == 'open_settings'
               for key in ['actual_sdk_model_failure', 'actual_missing_install'])
    assert m['dismissed_snapshot']['items'] == [] and m['native_snapshot_ms']['samples'] == 30
    assert capture['actual_root'] and capture['actual_wasapi'] and capture['own_silent_process']
    assert not capture['natural_microphone_test'] and not capture['asr_quality_claim']
    assert capture['running']['task'] == capture['stopped']['task']
    assert capture['running']['state'] == 'running' and capture['stopped']['state'] == 'cancelled'
    assert proxy['actual_root'] and proxy['actual_codex_proxy']
    assert proxy['notice']['state'] == 'completed' and proxy['notice']['action'] == 'open_conversation'
    assert chat['actual_installed_codex'] and chat['model'] == 'gpt-6.1-sol'
    assert len(cancel['rows']) == 2
    for row in cancel['rows']:
        assert row['broker_and_worker_exited_at_join'] and row['source_revisions'] == 1
        assert row['job_state'] == row['notice']['state'] == 'cancelled'
    for report in [native, capture]:
        assert sha(ROOT/report['binary_file']) == report['binary_sha256']
    regular = counts('.local/1116-notification-current-tests.log')
    explicit = counts('.local/1116-notification-current-explicit.log')
    assert regular == [65, 0, 13], regular
    assert explicit == [3, 0, 0], explicit
    logs = [
        ('1116-notification-final-native-build.log', 'native-build.log', 'Finished `dev` profile'),
        ('1116-notification-ui-build.log', 'ui-build.log', 'built in'),
        ('1116-notification-current-clippy.log', 'clippy.log', 'Finished `dev` profile'),
        ('1116-notification-current-tests.log', 'regular-tests.log', 'test result: ok.'),
        ('1116-notification-current-explicit.log', 'explicit-tests.log', 'test result: ok.'),
        ('1116-notification-fresh-final-native.log', 'native.log', 'PASS'),
    ]
    for source, _, marker in logs:
        raw = (ROOT/'.local'/source).read_text(encoding='utf8')
        assert marker in raw and 'error:' not in raw, source
    # Pin the exact executables from the executed log before later Cargo invocations.
    pins = ROOT/'.local'/('notification-final-test-pins-'+str(uuid.uuid4()))
    pins.mkdir()
    test_pins = {}
    raw = (ROOT/'.local/1116-notification-current-explicit.log').read_text(encoding='utf8')
    for name in ['desktop_chat', 'desktop_imports', 'desktop_notifications']:
        match = re.search(r'Running tests\\'+name+r'\.rs \(([^)]+)\)', raw)
        assert match, name
        source = ROOT/match[1]
        target = pins/(name+'.exe')
        shutil.copyfile(source, target)
        test_pins[name] = {'binary_file': target.relative_to(ROOT).as_posix(), 'sha256': sha(target)}
    assert test_pins['desktop_notifications']['sha256'] == capture['binary_sha256']
    OUT.mkdir(parents=True)
    for file, value in [('native.json', native), ('actual-capture.json', capture),
                        ('actual-proxy-agent.json', proxy), ('single-import-cancel.json', cancel)]:
        value.pop('folder', None)
        write(OUT/file, value)
    write(OUT/'test-binary-pins.json', test_pins)
    screenshots = [f'native-{name}.png' for name in [
        'pi-completed', 'waiting-approval', 'pi-cancelled', 'mixed-media', 'memory-partial',
        'withdrawn', 'model-failed', 'health-failed', 'dismissed']]
    for name in screenshots:
        shutil.copyfile(ROOT/'artifacts/notifications'/name, OUT/name)
    for source, name, _ in logs:
        clean_log('.local/'+source, OUT/name)
    history = OUT/'historical-failures'
    history.mkdir()
    for name in ['first-asr-range-failure', 'second-checkbox-failure', 'third-receipt-field-failure',
                 'fourth-transcription-state-timeout']:
        for extension in ['json', 'png']:
            source = ROOT/'artifacts/notifications/pre-legacy'/(name+'.'+extension)
            assert source.is_file(), source
            shutil.copyfile(source, history/source.name)
    for name in ['first-pre-poll-pi-cancelled.png', 'first-pre-poll-mixed-media.png', 'first-pre-poll-withdrawn.png']:
        shutil.copyfile(ROOT/'artifacts/notifications/pre-legacy'/name, history/name)
    for name in ['1116-notification-actual-capture.log', '1116-notification-native-tests.log',
                 '1116-notification-native-range-fixed.log', '1116-notification-native-cold-resume.log',
                 '1116-notification-native-receipt-fixed-resume.log']:
        clean_log('.local/'+name, history/name)
    sources = [
        'Cargo.lock', 'apps/windows/src/features/notifications/NotificationCenter.tsx',
        'crates/notifications/src/lib.rs', 'crates/notifications/src/producer.rs',
        'crates/notifications/tests/center.rs', 'crates/notifications/tests/producer.rs',
        'crates/app-runtime/src/chat.rs', 'crates/app-runtime/src/desktop_audio.rs',
        'crates/app-runtime/src/desktop_import_analysis.rs', 'crates/app-runtime/src/desktop_import_speech.rs',
        'crates/app-runtime/src/desktop_imports.rs', 'crates/app-runtime/src/desktop_pi.rs',
        'crates/app-runtime/src/desktop_root.rs', 'crates/app-runtime/src/desktop_root_agent.rs',
        'crates/app-runtime/src/desktop_root_notifications.rs', 'crates/app-runtime/src/lib.rs',
        'crates/app-runtime/src/pi_versions.rs', 'crates/app-runtime/src/work_registry.rs',
        'crates/app-runtime/src/desktop_notice_health.rs', 'crates/app-runtime/tests/desktop_notifications.rs',
        'crates/app-runtime/tests/desktop_chat.rs', 'crates/app-runtime/tests/cases/default_import_cancel.rs',
        'evals/modules/NTF/native-notifications.cjs', 'evals/modules/NTF/native-ui-review.cjs',
        'specs/notifications/README.md', 'specs/notifications/producer-integration.md',
        'tools/build/record-notification-producers.py',
    ]
    write(OUT/'source-sha256.json', {file: sha(ROOT/file) for file in sources})
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(), 'card': 'NTF-003',
        'card_acceptance': 'Implemented and self-reviewed by Codex; V1 V2 V3 only.',
        'native_checks': 11, 'native_fresh_profile': True,
        'production_binary_sha256': native['binary_sha256'], 'configured_model': m['actual_model'],
        'rust_regular': regular, 'rust_explicit': explicit, 'unique_rust_tests_passed': 68,
        'default_ignored': 13, 'explicitly_run_default_ignored': 3, 'remaining_not_run': 10,
        'read_ended_total': [3, 3], 'memory_completed_total': [2, 3],
        'actual_asr': {'text': unit['text'], 'start_ms': 220, 'end_ms': 2724},
        'native_snapshot_ms': m['native_snapshot_ms'], 'snapshot_items': 0,
        'screenshots_reviewed': screenshots, 'MVP_complete': False,
        'limits': [
            'Small actual public document/audio plus an authored invalid PDF; not a general memory quality matrix.',
            '65-second cancellation input repeats public speech, not a natural 65-second meeting recording.',
            'Live WASAPI checks use an own silent process, not natural microphone or ASR quality.',
            'Single-parser cancellation includes a deliberate trusted observer hold; not a latency SLA.',
            '30 snapshot timings are for an empty center on this machine in debug; not 100/200-row or release performance.',
            'Unsupported actual SDK model and genuinely missing installation are negative cases, not paid-service outage claims.',
            '13 default environment cases are separated: 3 explicitly passed, 10 not run in this scope.',
            'Historical failures use earlier binaries and are not counted among the fresh 11 passed scenarios.',
            'Notifications are session technical status; durable jobs, OS Toast, UIW-010 scale and full MVP have separate cards.',
        ],
    }
    write(OUT/'metrics.json', metrics)
    print(json.dumps({k: v for k, v in metrics.items() if k not in ['screenshots_reviewed', 'limits']}, ensure_ascii=False))


if __name__ == '__main__':
    main()
