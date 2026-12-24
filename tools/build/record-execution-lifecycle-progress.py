"""Freeze the EXE lifecycle provider slice without accepting the whole MVP."""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "evals/modules/EXE/evidence-progress/lifecycle"
OUT.mkdir(parents=True, exist_ok=True)


def clean(name):
    return "\n".join(x for x in (ROOT / ".local" / name).read_text(
        encoding="utf8", errors="replace").splitlines()
        if "LNK4099" not in x and "linker stdout:" not in x) + "\n"


tests = clean("execution-lifecycle-final-tests.log")
lint = clean("execution-lifecycle-final-clippy.log")
perf = clean("execution-lifecycle-performance.log")
for log in [tests, lint, perf]:
    assert "test result: FAILED" not in log and "\nerror:" not in log and "error[" not in log
assert "Finished" in lint
for case in ["deleting_original_retires_transitive", "active_dispatch_stays_pending", "durable_denial_survives", "scope_actions_export"]:
    assert case in tests
metrics = json.loads(re.search(r"EXE_LIFECYCLE_PERF (\{[^\n]+\})", perf)[1])
assert metrics["seed_runs"] == 61 and metrics["inspect_samples"] == 30
assert metrics["actual_sqlcipher"] and metrics["actual_ing_impact"] and not metrics["model_called"]
passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed;", tests)))
for name, data in [("tests.log", tests), ("clippy.log", lint), ("performance.log", perf),
                   ("initial-test-compile-failure.log", clean("execution-lifecycle-first-tests.log"))]:
    (OUT / name).write_text(data, encoding="utf8")
(OUT / "metrics.json").write_text(json.dumps({"ordinary_test_executions": passed, **metrics}, indent=2) + "\n", encoding="utf8")
paths = ["crates/execution/src/execution_lifecycle.rs", "crates/execution/src/run_state.rs",
         "crates/execution/src/artifacts.rs", "crates/execution/tests/run_state.rs",
         "crates/execution/tests/cases/lifecycle.rs", "crates/app-runtime/src/schema.rs",
         "crates/app-runtime/src/lifecycle_impact.rs", "crates/app-runtime/tests/artifact_handoff.rs",
         "crates/app-runtime/tests/cases/execution_lifecycle.rs", "specs/execution/lifecycle.md"]
(OUT / "source-sha256.json").write_text(json.dumps({p: hashlib.sha256((ROOT / p).read_bytes()).hexdigest() for p in paths}, indent=2) + "\n", encoding="utf8")
print(json.dumps({"ordinary_test_executions": passed, "performance": metrics, "MVP_complete": False}))
