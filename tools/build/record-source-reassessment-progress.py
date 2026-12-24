"""Freeze actual source lifecycle, new parser revision and debug metadata cost."""
from pathlib import Path
import hashlib
import json
import re
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/"evals/modules/ING/evidence-progress/reassessment"
OUT.mkdir(parents=True,exist_ok=True)
def clean(name):
    return "\n".join(x for x in (ROOT/".local"/name).read_text(encoding="utf8",errors="replace").splitlines() if "LNK4099" not in x and "linker stdout:" not in x)+"\n"
tests=clean("source-reassessment-all-tests.log")+clean("source-reassessment-final-provider-tests.log")
lint=clean("source-reassessment-final-clippy.log");perf=clean("source-reassessment-final-performance.log");actual_log=clean("source-reassessment-actual-last.log")
for log in [tests,lint,perf,actual_log]:
    assert "test result: FAILED" not in log and "error[" not in log and "\nerror:" not in log
assert "Finished" in lint
for case in ["reindex_rechecks_retained_evidence", "authorized_source_not_stored_locally", "full_source_port_retains_actual_locked_blob", "scope_closed_run"]: assert case in tests
actual=json.loads((ROOT/"artifacts/import/current-job-progress.json").read_text(encoding="utf8"))
assert actual["rows"][0]["reparse"]["metadata_reassessment_kept_revision"]==2
assert actual["rows"][0]["reparse"]["actual_parser_new_revision"]["number"]==3
metrics=json.loads(re.search(r"SOURCE_REASSESSMENT_PERF (\{[^\n]+\})",perf)[1]);assert metrics["seed_sources"]==100 and metrics["memory_pending_sources"]==100 and not metrics["parser_rerun"]
passed=sum(map(int,re.findall(r"test result: ok\. (\d+) passed;",tests)))
for name,data in [("tests.log",tests),("clippy.log",lint),("performance.log",perf),("actual-reparse.log",actual_log),("initial-wrong-journal-column-failure.log",clean("source-reassessment-first-tests.log"))]:
    (OUT/name).write_text(data,encoding="utf8")
for name,data in [("actual.json",actual),("metrics.json",{"ordinary_test_executions":passed,**metrics})]:
    (OUT/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+"\n",encoding="utf8")
paths=["crates/ingestion/src/source_reassessment.rs","crates/ingestion/src/source_lifecycle.rs","crates/ingestion/src/source_store.rs","crates/ingestion/tests/lifecycle.rs","crates/ingestion/tests/cases/reassessment.rs","crates/app-runtime/src/schema.rs","crates/app-runtime/tests/import_jobs.rs","specs/ingestion/reassessment.md","specs/ingestion/lifecycle-cleanup.md"]
(OUT/"source-sha256.json").write_text(json.dumps({p:hashlib.sha256((ROOT/p).read_bytes()).hexdigest() for p in paths},indent=2)+"\n",encoding="utf8")
binary=re.search(r"\((target\\debug\\deps\\import_jobs-[a-f0-9]+\.exe)\)",actual_log)[1].replace("\\","/")
(OUT/"binary-provenance.json").write_text(json.dumps({"actual_binary":binary,"sha256":hashlib.sha256((ROOT/binary).read_bytes()).hexdigest(),"parser_identity":actual["parser_identity"],"ocr_identity":actual["ocr_identity"]},indent=2)+"\n",encoding="utf8")
print(json.dumps({"ordinary_test_executions":passed,"performance":metrics,"actual_reparse_revision":3,"MVP_complete":False}))
