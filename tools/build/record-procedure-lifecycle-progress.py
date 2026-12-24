"""Freeze the PRC lifecycle provider and the actual local-model consumer."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/"evals/modules/PRC/evidence-progress/lifecycle"
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return "\n".join(x for x in (ROOT/".local"/name).read_text(encoding="utf8",errors="replace").splitlines() if "LNK4099" not in x and "linker stdout:" not in x)+"\n"
tests=clean("procedure-lifecycle-final-tests.log")
extra=clean("procedure-lifecycle-extra-test.log")
lint=clean("procedure-lifecycle-final-clippy.log")
perf=clean("procedure-lifecycle-performance.log")
actual_log=clean("procedure-lifecycle-actual-local.log")
for log in [tests,extra,lint,perf,actual_log]:
    assert "test result: FAILED" not in log and "error[" not in log and "\nerror:" not in log
assert "Finished" in lint and "PRC_ACTUAL_LIFECYCLE" in actual_log
actual=json.loads((ROOT/"artifacts/procedures/native-lifecycle.json").read_text(encoding="utf8"))
assert actual["actual"]["actual_local_model"] and actual["actual"]["actual_appcontainer"]
assert actual["actual"]["lifecycle"]["withdrawn_objects"]==2 and len(actual["portable"]["objects"])==5
metrics=json.loads(re.search(r"PRC_LIFECYCLE_PERF (\{[^\n]+\})",perf)[1])
assert metrics["seed_examples"]==200 and metrics["cleanup_targets"]==100 and not metrics["model_called"]
passed=sum(map(int,re.findall(r"test result: ok\. (\d+) passed;",tests+extra)))
for name,log in [("tests.log",tests),("parameter-dependency-test.log",extra),("clippy.log",lint),("performance.log",perf),("actual-local-model.log",actual_log),
                 ("initial-test-compile-failure.log",clean("procedure-lifecycle-first-tests.log")),
                 ("initial-out-of-selection-cursor-expectation-failure.log",clean("procedure-lifecycle-second-tests.log"))]:
    (OUT/name).write_text(log,encoding="utf8")
(OUT/"actual.json").write_text(json.dumps(actual,ensure_ascii=False,indent=2)+"\n",encoding="utf8")
(OUT/"metrics.json").write_text(json.dumps({"ordinary_test_executions":passed,"actual_local_model_executions":1,**metrics},indent=2)+"\n",encoding="utf8")
binary=re.search(r"\((target\\debug\\deps\\examples-[a-f0-9]+\.exe)\)",actual_log)[1].replace("\\","/")
(OUT/"binary-provenance.json").write_text(json.dumps({"actual_binary":binary,"sha256":hashlib.sha256((ROOT/binary).read_bytes()).hexdigest(),"actual_model_identity":actual["actual"]["model_identity"],"ordinary_suite_has_a_separate_feature_unified_binary":True},indent=2)+"\n",encoding="utf8")
paths=["crates/procedures/src/lifecycle.rs","crates/procedures/src/examples.rs","crates/procedures/src/candidate_store.rs","crates/procedures/src/method_store.rs","crates/procedures/src/lib.rs","crates/procedures/tests/examples.rs","crates/procedures/tests/cases/lifecycle.rs","crates/procedures/Cargo.toml","crates/app-runtime/src/schema.rs","crates/app-runtime/Cargo.toml","Cargo.lock","specs/procedures/lifecycle.md","specs/procedures/reuse.md"]
(OUT/"source-sha256.json").write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+"\n",encoding="utf8")
print(json.dumps({"ordinary_test_executions":passed,"actual_local_model_executions":1,"performance":metrics,"MVP_complete":False}))
