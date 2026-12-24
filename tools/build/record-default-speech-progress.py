"""Archive real default-Root speech composition and its unaltered failure history."""
from pathlib import Path
import hashlib,json,re,shutil,subprocess,unicodedata,math
ROOT=Path(__file__).resolve().parents[2];OUT=ROOT/'evals/modules/OPS/evidence-progress/default-speech';OUT.mkdir(parents=True,exist_ok=True)
def clean(name):return '\n'.join(s for s in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if not any(x in s for x in ['LNK4099','sqlcipher_mlock','linker stdout:']))+'\n'
read=lambda p:json.loads((ROOT/p).read_text(encoding='utf8'));sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
logs={name:clean(source) for name,source in {'tests.log':'import-speech-tests-final.log','actual.log':'import-speech-actual-final.log','clippy.log':'import-speech-clippy-final.log','native-build.log':'import-speech-native-build.log','native.log':'import-speech-native.log','native-regression.log':'import-speech-native-regression.log','browser.log':'import-speech-browser.log'}.items()}
for name,value in logs.items():assert 'test result: FAILED' not in value and '\nerror:' not in value and 'error[' not in value,name
assert '3 passed; 0 failed' in logs['actual.log'] and 'Finished' in logs['clippy.log']
matrix=read('artifacts/speech/default-import.json');manifest=read('artifacts/speech/default-import-fixtures.json');question=read('artifacts/speech/default-audio-question.json');cancel=read('artifacts/speech/default-import-cancel.json');native=read('artifacts/desktop/speech-native.json');regression=read('artifacts/desktop/desktop-root-native.json');browser=read('artifacts/desktop/shell-browser.json')
assert len(matrix['cases'])==len(manifest['cases'])==22 and matrix['long_term_cold_and_delete'] and cancel['parent_exited'] and cancel['late_read_denied'] and question['both_scopes_closed'] and question['persistent_content_rows']==0
for value,n in [(native,6),(regression,9),(browser,7)]:assert len(value['checks'])==n and all(c['passed'] for c in value['checks']) and not value['page_errors']
for value in [native,regression]:assert value['binary_sha256']==sha(ROOT/value['binary_file'])==sha(ROOT/'target/debug/memoweave-desktop.exe')
for r,c in zip(matrix['cases'],manifest['cases']):assert r['id']==c['id'] and r['sha256']==c['sha256']==sha(ROOT/c['path']) and r['persistent_content_rows']==0 and r['closed']
for name,value in logs.items():(OUT/name).write_text(value,encoding='utf8')
for name in ['import-speech-initial-compile.log','import-speech-initial-empty.log','import-speech-vad-negative.log','import-speech-initial-partial.log','import-speech-fragmented-asr.log','import-speech-question-field-compile.log']:(OUT/name).write_text(clean(name),encoding='utf8')
for name in ['import-speech-vad-negative.json','import-speech-fragmented-asr.json']:shutil.copyfile(ROOT/'.local'/name,OUT/name)
for name,value in [('matrix.json',matrix),('input-manifest.json',manifest),('question.json',question),('cancel.json',cancel),('native.json',native),('native-regression.json',regression),('browser.json',browser)]:(OUT/name).write_text(json.dumps(value,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
for name in ['speech-native-answer.png','speech-native-long-term.png']:shutil.copyfile(ROOT/'artifacts/desktop'/name,OUT/name)
def norm(value):return ''.join(c.lower() for c in unicodedata.normalize('NFKC',value) if unicodedata.category(c)[0] in ('L','N'))
def distance(a,b):
    previous=list(range(len(b)+1))
    for i,x in enumerate(a,1):
        row=[i]
        for j,y in enumerate(b,1):row.append(min(row[-1]+1,previous[j]+1,previous[j-1]+(x!=y)))
        previous=row
    return previous[-1]
def quantile(xs,p):return sorted(xs)[max(0,math.ceil(len(xs)*p)-1)]
annotated=[r for r in matrix['cases'] if r['truth']];characters=sum(len(norm(r['truth'])) for r in annotated);errors=sum(distance(norm(r['truth']),norm(r['hypothesis'])) for r in annotated)
short=[r for r,c in zip(matrix['cases'],manifest['cases']) if c['expect']=='speech' and c['id']!='public_meeting_replay_65s'];times=[r['elapsed_ms'] for r in short];rtfs=[r['elapsed_ms']/1000/r['duration'] for r in short]
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'actual_root_tests':3,'frozen_matrix_cases':22,'annotated_meeting_utterances':len(annotated),'reference_characters':characters,'character_errors':errors,'subset_CER':errors/characters,'short_audio_samples':len(short),'short_end_to_end_p50_ms':quantile(times,.5),'short_end_to_end_p95_ms':quantile(times,.95),'short_end_to_end_rtf_p95':quantile(rtfs,.95),'first_cold_audio_ms':matrix['cases'][0]['elapsed_ms'],'component_setup_ms':matrix['setup_ms'],'public_replay_65s_ms':next(r['elapsed_ms'] for r in matrix['cases'] if r['id']=='public_meeting_replay_65s'),'cancel_after_first_utterance_ms':cancel['elapsed_ms'],'root_question_ms':question['elapsed_ms'],'failed_matrix_executions_before_fixes':4,'actual_native_question_executions':1,'native_checks':6,'native_regression_checks':9,'browser_demo_checks':7,'native_metrics':native['metrics'],'MVP_complete':False,'limits':'Debug build; 19 short audio samples include four encodings of one recording. Subset CER is not a new SPC quality acceptance. Matrix overlaps part of ordinary build time. Cancel observes parent completion, not kernel handles; no continuous capture, speaker identity or full work understanding acceptance.'}
(OUT/'metrics.json').write_text(json.dumps(metrics,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
paths=['Cargo.lock','crates/app-runtime/Cargo.toml','crates/app-runtime/src/desktop_import_speech.rs','crates/app-runtime/src/desktop_imports.rs','crates/app-runtime/src/desktop_question_inputs.rs','crates/app-runtime/src/desktop_root.rs','crates/app-runtime/src/work_registry.rs','crates/app-runtime/src/lib.rs','crates/app-runtime/tests/desktop_speech.rs','crates/speech/src/lib.rs','crates/speech/src/raw_import.rs','crates/speech/tests/raw_import.rs','crates/desktop-api/src/lib.rs','apps/windows/src/bridge.ts','apps/windows/src/features/import/ImportTray.tsx','evals/modules/SPC/prepare_default_import.py','evals/modules/SPC/asr-selection.manifest.json','evals/modules/UIW/speech-native.cjs','specs/operations/default-import-speech.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:sha(ROOT/p) for p in paths},indent=2)+'\n',encoding='utf8')
exe=ROOT/'target/debug/deps/desktop_speech-1238002abeb14f0e.exe';assert exe.exists();(OUT/'binary-provenance.json').write_text(json.dumps({'native_sha256':native['binary_sha256'],'actual_test_executable':exe.relative_to(ROOT).as_posix(),'actual_test_executable_sha256':sha(exe),'post_actual_change':'Only nested-if collapse required by strict Clippy; final native composition exercises the final source.'},indent=2)+'\n',encoding='utf8')
boundary=subprocess.run([str(ROOT/'.venv/Scripts/python.exe'),str(ROOT/'tools/contracts/check_boundaries.py')],capture_output=True,encoding='utf8',check=True).stdout;assert not json.loads(boundary)['errors'];(OUT/'boundaries.json').write_text(boundary,encoding='utf8');print(json.dumps(metrics))
