"""Freeze actual UND lifecycle, portable consumer, failures and debug measurements."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/"evals/modules/UND/evidence-progress/lifecycle"
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return "\n".join(x for x in (ROOT/".local"/name).read_text(encoding="utf8",errors="replace").splitlines() if "LNK4099" not in x and "linker stdout:" not in x)+"\n"
tests=clean("understanding-lifecycle-final-tests.log")
lint=clean("understanding-lifecycle-last-clippy.log")
perf=clean("understanding-lifecycle-performance.log")
for s in [tests,lint,perf]:
    assert "test result: FAILED" not in s and "error[" not in s and "\nerror:" not in s
assert "Finished" in lint
for case in ["actual_saved_work_exports_through_und", "actual_portable_projection_revisions", "blocked_actual_cleanup", "reindex_withdraws_old_derivatives"]:
    assert case in tests
metrics=json.loads(re.search(r"UND_LIFECYCLE_PERF (\{[^\n]+\})",perf)[1])
assert metrics["seed_events"]==100 and metrics["portable_objects"]==200 and not metrics["export_writes"] and not metrics["model_called"]
passed=sum(map(int,re.findall(r"test result: ok\. (\d+) passed;",tests)))
for name,data in [("tests.log",tests),("clippy.log",lint),("performance.log",perf),
                  ("initial-integer-compile-failure.log",clean("understanding-lifecycle-first-check.log")),
                  ("initial-test-api-failure.log",clean("understanding-lifecycle-first-tests.log")),
                  ("initial-authored-stage-expectation-failure.log",clean("understanding-lifecycle-second-tests.log")),
                  ("initial-concurrent-cleanup-failure.log",clean("understanding-lifecycle-ordinary-tests.log"))]:
    (OUT/name).write_text(data,encoding="utf8")
(OUT/"metrics.json").write_text(json.dumps({"ordinary_test_executions":passed,**metrics},indent=2)+"\n",encoding="utf8")
paths=["crates/understanding/src/lifecycle.rs","crates/understanding/src/understanding_portable.rs","crates/understanding/src/episode_lifecycle.rs","crates/understanding/src/outcome_lifecycle.rs","crates/understanding/src/outcomes.rs","crates/understanding/src/work_threads.rs","crates/understanding/src/project_reviews.rs","crates/understanding/tests/outcomes.rs","crates/understanding/tests/cases/lifecycle.rs","crates/app-runtime/src/schema.rs","crates/app-runtime/tests/cases/execution_lifecycle.rs","crates/app-runtime/tests/cases/event_details.rs","crates/lifecycle/src/deletion.rs","crates/lifecycle/tests/actual_pipeline.rs","specs/understanding/lifecycle-cleanup.md"]
(OUT/"source-sha256.json").write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+"\n",encoding="utf8")
print(json.dumps({"ordinary_test_executions":passed,"performance":metrics,"MVP_complete":False}))
