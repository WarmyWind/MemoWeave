"""Freeze the data-control implementation and measured Root regressions."""
import hashlib
import json
from datetime import datetime, timedelta, timezone
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[2]
DEST = ROOT / 'evals/modules/LIF/evidence-progress/default-data-controls'
LOG_NAMES = {
    'ingestion-catalog': '1118-lifecycle-catalog-tests.log',
    'first-journal-regression': '1118-data-deletion-journal.log',
    'second-journal-regression': '1118-data-deletion-journal-2.log',
    'stamped-journal-retention-and-races': '1118-data-stamped-journal.log',
    'root-data-controls': '1118-data-default-root-runtime.log',
    'root-capture-and-emergency': '1118-prior-control-root-runtime.log',
    'real-wasapi-pause': '1118-unified-pause-real-wasapi.log',
    'real-wgc-pause': '1118-unified-pause-real-wgc.log',
    'real-public-player-regression': '1118-data-slice-public-audio.log',
    'strict-all-targets': '1118-data-impact-strict-final.log',
    'native-build-failure': '1118-data-control-native-build.log',
}


def readable_log(name):
    value = (ROOT / '.local' / name).read_text(encoding='utf-8', errors='replace')
    lines = [line for line in value.splitlines()
             if len(line) < 1500 and 'LNK4099' not in line and 'linker stdout:' not in line]
    return '\n'.join(lines) + '\n'


def totals(value):
    counts = re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', value)
    assert counts and all(int(group[1]) == 0 for group in counts)
    return {'passed': sum(int(group[0]) for group in counts), 'ignored': sum(int(group[2]) for group in counts)}


def main():
    assert not DEST.exists(), 'retain original evidence'
    logs = {name: readable_log(source) for name, source in LOG_NAMES.items()}
    retention = logs['stamped-journal-retention-and-races']
    assert 'stale_storage_sequence_rejects_confirmed_preview' in retention
    assert 'resurrected=0' in retention
    assert 'reopened_denied=true' in retention
    assert 'memory allocation of ' in logs['native-build-failure']
    assert 'Finished `dev` profile' in logs['strict-all-targets']
    assert 'SCR_DEFAULT_PAUSE real_wgc_ocr=true' in logs['real-wgc-pause']
    assert 'WAC_DEFAULT_PAUSE actual_wasapi=true' in logs['real-wasapi-pause']
    data = {
        'recorded_at': datetime.now(timezone(timedelta(hours=8))).isoformat(),
        'task_status': 'in_progress', 'accepted': False, 'MVP_complete': False,
        'test_counts': {name: totals(logs[name]) for name in [
            'ingestion-catalog', 'stamped-journal-retention-and-races', 'root-data-controls',
            'root-capture-and-emergency', 'real-wasapi-pause', 'real-wgc-pause']},
        'native_gui_binary_built': False, 'native_gui_scenario_run': False,
        'scope': 'Real SQLCipher and default Windows Root, authorized owned process WASAPI and public-window WGC with local OCR. Hardware lock, mic route, Pi work cancellation and remote receipts have separate gates.',
        'retention_catalog_perf': json.loads(next(line.partition(' ')[2] for line in retention.splitlines() if line.startswith('RETENTION_PERF '))),
        'public_audio_result': 'passed' if 'test result: ok. 1 passed; 0 failed' in logs['real-public-player-regression'] else 'failed',
        'real_pause_observations': [line for log in ['real-wasapi-pause','real-wgc-pause'] for line in logs[log].splitlines()
                                    if line.startswith(('WAC_DEFAULT_PAUSE ', 'SCR_DEFAULT_PAUSE '))],
    }
    git = str(ROOT / '.tools/mingit/cmd/git.exe')
    names = subprocess.check_output([git, 'ls-files', '--modified', '--others', '--exclude-standard', '-z'], cwd=ROOT).decode().split('\0')
    source_roots = ('crates/', 'apps/windows/src/', 'specs/', 'tools/build/', 'evals/modules/UIW/')
    data['source_sha256'] = {name: hashlib.sha256((ROOT/name).read_bytes()).hexdigest()
                             for name in names if name.startswith(source_roots) and (ROOT/name).is_file()}
    DEST.mkdir(parents=True)
    for name, value in logs.items():
        (DEST / (name + '.log')).write_text(value, encoding='utf-8')
    (DEST / 'metrics.json').write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({'folder': str(DEST.relative_to(ROOT)), 'accepted': False, 'test_counts': data['test_counts']}))


if __name__ == '__main__':
    main()
