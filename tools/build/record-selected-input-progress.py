"""Freeze the RET explicit-input provider checks; Root attachment wiring remains separate."""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'evals/modules/RET/evidence-progress/selected-inputs'
OUT.mkdir(parents=True,exist_ok=True)
logs={name:'\n'.join(line for line in (ROOT/'.local'/source).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in line and 'sqlcipher_mlock' not in line and 'linker stdout:' not in line)+'\n' for name,source in [('tests.log','ret-selected-inputs.log'),('clippy.log','ret-selected-clippy.log')]}
for name,body in logs.items():
    assert 'error[' not in body and 'test result: FAILED' not in body and '\nerror:' not in body,name
    assert 'Finished' in body,name
    (OUT/name).write_text(body,encoding='utf8')
for case in ['explicit_nonmatching_inputs_are_mandatory','selected_run_only_input_rejects_cross_run','oversized_selected_input_requires_staging']:
    assert any(case in line and ' ... ok' in line for line in logs['tests.log'].splitlines()),case
metrics={'ordinary_executions':sum(map(int,re.findall(r'test result: ok\. (\d+) passed;',logs['tests.log']))),'new_provider_cases':3,'actual_repositories':True,'packing_counter':'controlled fixture, not actual local vocabulary','native_attachment_wiring_complete':False,'MVP_complete':False}
(OUT/'metrics.json').write_text(json.dumps(metrics,indent=2)+'\n',encoding='utf8')
paths=['crates/retrieval/src/cache.rs','crates/retrieval/src/context_builder.rs','crates/retrieval/tests/cases/context_handoff.rs','crates/app-runtime/src/chat.rs','crates/app-runtime/tests/cases/context_egress.rs','crates/tasks/tests/cases/snapshots.rs','specs/retrieval/context-handoff.md']
(OUT/'source-sha256.json').write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+'\n',encoding='utf8')
print(json.dumps(metrics))
