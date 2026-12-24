"""Freeze SCR-005 without turning known OCR failures into quality successes."""
from pathlib import Path
from datetime import datetime, timezone, timedelta
import hashlib
import json
import re
import shutil
import uuid

import psutil

ROOT = Path(__file__).resolve().parents[2]
FINAL = ROOT / 'evals/modules/SCR/evidence/fallback-quality'
BASE = ROOT / 'artifacts/screen/scr005-fixed-final'

def sha(path): return hashlib.sha256(path.read_bytes()).hexdigest()
def read(path): return json.loads(path.read_text(encoding='utf-8-sig'))
def write(path, obj): path.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
def log(name):
    raw = (ROOT / '.local' / name).read_bytes()
    value = raw.decode('utf-16') if raw.startswith((b'\xff\xfe', b'\xfe\xff')) else raw.decode('utf-8', errors='replace')
    return '\n'.join(line for line in value.splitlines() if len(line) < 1200 and not any(x in line for x in ['LNK4099', 'linker stdout:', 'libopenssl_sys-', 'sqlcipher_mlock'])) + '\n'

def main():
    assert not FINAL.exists(), 'immutable evidence already exists'
    manifest = read(BASE / 'manifest.json'); report = read(BASE / 'quality-report.json')
    assert len(manifest['samples']) == report['samples'] == report['complete_denominator'] == 50
    assert sha(BASE / 'manifest.json') == report['fixed_manifest_sha256'] == 'd8bf0893dd168dbe359e593ec4d80559f61f1298407f30094615ceb0d365aaab'
    for row in manifest['samples']: assert sha(ROOT / row['path']) == row['sha256']
    assert report['authored_truth']['samples'] == 40 and report['authored_truth']['edit_errors'] == 43 and report['authored_truth']['reference_chars'] == 705
    assert report['literal_key_fields'] == {'correct': 22, 'total': 23}
    assert report['actual_application_markers'] == {'correct': 6, 'total': 7}
    assert report['empty_or_chrome_controls'] == {'correct': 3, 'total': 3}
    assert report['parser_versions'] == ['SCR.visible.v2'] and not report['remaining_observed_processes']
    assert report['actual_generative_model_calls'] == 0
    for row in report['results']:
        assert row['all_boxes_within_authorized_region']
    black = next(row for row in report['results'] if row['id'] == 'actual-vscode')
    assert not black['marker_recognized'] and black['observed_text'] == '\u53e3'
    native = read(BASE / 'native-inputs.json'); extra = read(ROOT / 'artifacts/screen/scr005-settled-editor/native.json')
    assert native['actors_closed'] and extra['actors_closed']
    assert len(native['applications']) == 3 and all(not r['positive_UIA_marker'] for r in native['applications'])
    assert sha(ROOT / 'artifacts/screen/scr005-settled-editor/vscode.png') == extra['image_sha256']
    ordinary = log('1117-scr005-final-tests-serial.log')
    counts = [(int(a), int(b), int(c)) for a, b, c in re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored', ordinary)]
    assert sum(n for n, _, _ in counts) == 19 and sum(n for _, _, n in counts) == 3
    assert 'test result: FAILED' not in ordinary and '1 passed; 0 failed' in (BASE / 'inference.log').read_text(encoding='utf-8')
    lint = log('1117-scr005-clippy.log'); build = log('1117-scr005-native-build.log')
    assert 'Finished' in lint and 'error:' not in lint and 'Finished' in build and 'error:' not in build
    historical = read(ROOT / 'evals/modules/OPS/evidence-progress/task-deadline/actual.json')
    assert historical['cold_corrected_due'] and historical['invalid_due_no_write'] and historical['stale_revision_no_write']
    assert historical['due_survives_actual_model_reanalysis']
    historical_capture = read(ROOT / 'artifacts/screen/scr005-fixed/native-inputs.json')
    assert historical_capture['actors_closed'] and len(historical_capture['applications']) == 2
    owned = [native['owned_profile'].lower(), extra['profile'].lower()]
    live = []; inaccessible = 0
    for process in psutil.process_iter(['pid', 'exe', 'cmdline']):
        try:
            exe = (process.info['exe'] or '').lower(); command = ' '.join(process.info['cmdline'] or []).lower()
            inaccessible += int(not exe or not command)
            if any(folder in command or exe.startswith(folder + '\\') for folder in owned):
                live.append(process.pid)
        except (psutil.NoSuchProcess, psutil.AccessDenied): inaccessible += 1
    assert not live
    stage = ROOT / '.local' / ('scr005-freeze-' + uuid.uuid4().hex); stage.mkdir()
    shutil.copytree(BASE, stage / 'fixed')
    images = stage / 'inputs'; images.mkdir()
    for row in manifest['samples']:
        target = images / (row['id'] + '.png'); shutil.copyfile(ROOT / row['path'], target)
        assert sha(target) == row['sha256']
    shutil.copytree(ROOT / 'artifacts/screen/scr005-settled-editor', stage / 'settled-editor')
    shutil.copytree(ROOT / 'artifacts/screen/scr005-fixed', stage / 'failed-input-preparation')
    history = stage / 'historical-clock-failure'; history.mkdir()
    for name in ['actual.json', 'metrics.json', 'native.json']:
        shutil.copyfile(ROOT / 'evals/modules/OPS/evidence-progress/task-deadline' / name, history / name)
    names = ['1117-scr005-tests.log','1117-scr005-final-tests.log','1117-scr005-final-tests-serial.log','1117-scr005-inputs.log','1117-scr005-inputs-base.log','1117-scr005-actual.log','1117-scr005-settled.log','1117-scr005-clippy.log','1117-scr005-native-build.log','1117-scr005-boundaries.log','1117-scr005-schema.log','1117-scr005-schemas-final.log','1117-scr005-plan.log','1117-scr005-rustfmt.log']
    for name in names: (stage / name).write_text(log(name), encoding='utf-8')
    shutil.copyfile(ROOT / '.local/scr005-terminal-diagnostic.json', stage / 'base-python-console-diagnostic.json')
    public = ROOT / 'data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md'
    assert sha(public) == manifest['public_source']['sha256']
    shutil.copyfile(public, stage / 'FancyZones-DCR.md'); shutil.copyfile(ROOT / 'data/public/raw/microsoft-PowerToys/LICENSE', stage / 'PowerToys-LICENSE')
    sources = ['crates/capture-screen-windows/src/text_parser.rs','crates/capture-screen-windows/src/text_parser_tests.rs','crates/capture-screen-windows/src/text_fallback_tests.rs','crates/capture-screen-windows/src/text_diff.rs','crates/capture-screen-windows/src/bin/screen-probe.rs','evals/modules/SCR/freeze-quality-inputs.py','evals/modules/SCR/fixed-quality.py','evals/modules/SCR/settled-editor-probe.py','evals/modules/SCR/terminal-fixture.py','specs/screen/fallback-quality.md','specs/operations/research-1115.json','tools/build/record-screen-fallback.py']
    write(stage / 'source-sha256.json', {s: sha(ROOT / s) for s in sources})
    write(stage / 'manual-review.json', {'reviewed_images': ['fixed/actual-vscode.png','fixed/actual-writer.png','fixed/actual-terminal.png','fixed/authored-clock-00.png','settled-editor/vscode.png'], 'findings': ['Original VS Code capture is a startup-black shell; recognition failure is retained in the original 50.', 'Supplemental editor screenshot visibly contains the public fixture and sentinel, but has no second OCR or quality denominator.', 'Writer and terminal show only controlled public text; authored clock control is explicitly synthetic.']})
    write(stage / 'process-census.json', {'remaining_owned_profile_processes': live, 'metadata_inaccessible_or_empty': inaccessible, 'scope': 'Readable process metadata and separately recorded inference identities; not system-wide kernel handle proof.'})
    metrics = {key: value for key, value in report.items() if key != 'results'}
    metrics.update(recorded_at=datetime.now(timezone(timedelta(hours=8))).isoformat(), card='SCR-005', status='done', ordinary_unique_Rust_passed=19, default_ignored_Rust=3, explicitly_run_actual_Rust=1, ignored_not_run_in_this_increment=2, strict_workspace_all_targets=True, native_build_sha256=sha(ROOT / 'target/debug/memoweave-desktop.exe'), historical_correction_scope='Existing native user-correction chain includes older Qwen generation. Not rerun, not the current Agent quality baseline.', probe_binary_scope='Native probe SHA was not recorded at each original capture, so these are actual execution/output observations without an exact binary pin claim.', MVP_complete=False)
    write(stage / 'metrics.json', metrics)
    FINAL.parent.mkdir(parents=True, exist_ok=True); stage.rename(FINAL)
    print(json.dumps({k: metrics[k] for k in ['card','status','samples','ordinary_unique_Rust_passed','native_build_sha256','MVP_complete']}))

if __name__ == '__main__': main()
