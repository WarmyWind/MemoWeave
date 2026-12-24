"""Freeze current-job authority, real parser/OCR compatibility and read cost."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/"evals/modules/ING/evidence-progress/current-job"
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return "\n".join(x for x in (ROOT/".local"/name).read_text(encoding="utf8",errors="replace").splitlines() if "LNK4099" not in x and "linker stdout:" not in x)+"\n"
tests=clean("import-job-final-tests.log");lint=clean("import-job-final-clippy.log");perf=clean("import-job-lease-performance.log")
actual_log=clean("import-job-actual-final-after-lease.log");matrix_log=clean("import-job-legacy-matrix.log")
for log in [tests,lint,perf,actual_log,matrix_log]:
    assert "test result: FAILED" not in log and "error[" not in log and "\nerror:" not in log
assert "Finished" in lint and "ROOT_IMPORT_JOB" in actual_log
actual=json.loads((ROOT/"artifacts/import/current-job-progress.json").read_text(encoding="utf8"))
matrix=json.loads((ROOT/"artifacts/import/rust-matrix.json").read_text(encoding="utf8"))
provenance=json.loads((ROOT/".local/import-job-actual-provenance.json").read_text(encoding="utf8"))
for p,sha in provenance["source_sha256"].items(): assert hashlib.sha256((ROOT/p).read_bytes()).hexdigest()==sha,p
assert hashlib.sha256((ROOT/provenance["binary"]).read_bytes()).hexdigest()==provenance["binary_sha256"]
assert actual["actual_appcontainer"] and actual["actual_local_ocr"] and len(actual["rows"])==2
assert all(x["captured_policy_epoch"]==1 and x["processing_policy_epoch"]==2 for x in actual["rows"])
assert len(matrix["cases"])==27 and not matrix["failures"]
metrics=json.loads(re.search(r"LEASE_ADMISSION_PERF (\{[^\n]+\})",perf)[1]);assert metrics["positive_samples"]==2000 and not metrics["writes_during_admission"]
passed=sum(map(int,re.findall(r"test result: ok\. (\d+) passed;",tests)))
for name,log in [("tests.log",tests),("clippy.log",lint),("performance.log",perf),("actual-current-job.log",actual_log),("actual-legacy-matrix.log",matrix_log),
                 ("initial-missing-trait-compile-failure.log",clean("import-job-first-check.log")),
                 ("initial-test-type-compile-failure.log",clean("import-job-first-tests.log")),
                 ("initial-test-image-channel-failure.log",clean("import-job-actual-current.log"))]:
    (OUT/name).write_text(log,encoding="utf8")
for name,data in [("actual.json",actual),("legacy-matrix.json",matrix),("binary-provenance.json",provenance),("metrics.json",{"ordinary_test_executions":passed,"actual_test_executions":2,**metrics})]:
    (OUT/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+"\n",encoding="utf8")
paths=list(provenance["source_sha256"])+["crates/app-runtime/src/schema.rs","crates/app-runtime/src/lib.rs","crates/app-runtime/Cargo.toml","crates/job-runtime/tests/scheduler.rs","Cargo.lock","specs/ingestion/current-job.md","specs/ingestion/import-intent.md"]
(OUT/"source-sha256.json").write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+"\n",encoding="utf8")
print(json.dumps({"ordinary_test_executions":passed,"actual_matrix_cases":len(matrix["cases"]),"performance":metrics,"MVP_complete":False}))
