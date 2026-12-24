"""Freeze capture-control progress without accepting incomplete Root/device work."""
from datetime import datetime, timezone, timedelta
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

ROOT=Path(__file__).resolve().parents[2]
DEST=ROOT/'evals/modules/POL/evidence-progress/capture-pause-initial'


def main():
    assert not DEST.exists(),'retain previous immutable evidence'
    focused=ROOT/'.local/pol004-capture-admission-metadata-perf-fixed'
    metrics=json.loads((focused/'metrics.json').read_text(encoding='utf-8'))
    assert metrics['passed'] and not metrics['task_accepted']
    tests=(focused/'tests.log').read_text(encoding='utf-8')
    assert '4 passed; 0 failed; 0 ignored' in tests
    perf=[json.loads(line.split(' ',1)[1]) for line in tests.splitlines() if line.startswith('CAPTURE_ADMISSION_PERF ')]
    stop=[json.loads(line.split(' ',1)[1]) for line in tests.splitlines() if line.startswith('CAPTURE_STOP_PERF ')]
    assert len(perf)==6 and sum(row['iterations'] for row in perf)==15000
    assert len(stop)==3 and sum(row['checks'] for row in stop)==15000
    assert 'Finished' in (ROOT/'.local/1118-capture-emergency-epoch-strict.log').read_text(encoding='utf-8')
    for path,digest in metrics['source_sha256'].items():
        assert hashlib.sha256((ROOT/path).read_bytes()).hexdigest()==digest,path
    DEST.mkdir(parents=True)
    for name in ['metrics.json','tests.log','build.log','dependencies.log']:
        shutil.copy2(focused/name,DEST/('focused-'+name))
    attempts={'module-initial':'pol004-capture-admission-initial','module-perf-before-fix':'pol004-capture-admission-metadata-perf',
              'root-nonincremental':'pol004-default-root-nonincremental','root-compact-windows':'pol004-default-root-compact-windows'}
    for label,folder in attempts.items():
        for name in ['dependencies.log','build.log','tests.log','metrics.json']:
            source=ROOT/'.local'/folder/name
            if source.exists():
                body=source.read_text(encoding='utf-8',errors='replace')
                cleaned='\n'.join(line for line in body.splitlines() if len(line)<1400 and not any(term in line for term in ['LNK4099','libopenssl_sys-','linker stdout:']))
                (DEST/(label+'-'+name)).write_text(cleaned+'\n',encoding='utf-8')
    for name in ['1118-wac003-resume-check.log','1118-wac003-paused-strict.log','1118-screen-pause-strict.log','1118-screen-pause-strict-2.log',
                 '1118-capture-pause-check.log','1118-capture-pause-check-2.log','1118-capture-pause-strict.log',
                 '1118-capture-pause-final-strict.log','1118-capture-emergency-epoch-strict.log']:
        shutil.copy2(ROOT/'.local'/name,DEST/name)
    git=str(ROOT/'.tools/mingit/cmd/git.exe')
    names=subprocess.check_output([git,'ls-files','--modified','--others','--exclude-standard','-z'],cwd=ROOT).decode('utf-8').split('\0')
    prefixes=('crates/','apps/windows/src/','specs/','tools/build/')
    exact={'evals/modules/POL/capture-admission.rs','evals/modules/POL/default-root-control.rs'}
    sources={name:hashlib.sha256((ROOT/name).read_bytes()).hexdigest() for name in names if (name.startswith(prefixes) or name in exact) and (ROOT/name).is_file()}
    (DEST/'source-sha256.json').write_text(json.dumps(sources,indent=2)+'\n',encoding='utf-8')
    result={'recorded_at':datetime.now(timezone(timedelta(hours=8))).isoformat(),'tasks':['WAC-003','POL-004','UIW-007'],
            'status':'in_progress','accepted':False,'MVP_complete':False,'focused_functional_tests':3,'focused_metadata_performance_tests':1,
            'metadata_admission_samples':perf,'software_stop_samples':stop,'strict_all_targets':True,
            'default_Root_runtime_tests_passed':0,'new_native_host_built':False,
            'limits':['Authored ~2.2KiB metadata records and a live always-true parent gate; not physical audio, screenshots or complete permission/model latency.',
                      'Current Root capture control and public tests pass strict compile checks; six public runtime tests have not run.',
                      'Root nonincremental and Windows debug-disabled attempts both failed allocating memory in windows before compiling the Root; no process remains live.',
                      'An earlier performance harness moved a non-Copy enum; fixed, with failed build retained.',
                      'No HD-Player process was closed, no OS paging/editor settings changed, and no current GUI runtime is claimed.',
                      'Real WASAPI/WGC pause/resume, in-flight Pi inference, phone transport, physical lock and route matrix remain required.']}
    (DEST/'metrics.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf-8')
    print(json.dumps({'folder':str(DEST.relative_to(ROOT)),'functional_tests':3,'performance_tests':1,'accepted':False}))


if __name__=='__main__':
    main()
