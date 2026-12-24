"""Freeze the SCR provider increment for AGT-004, without accepting the card."""
from datetime import datetime
from pathlib import Path
import hashlib
import json
import math
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "evals/modules/AGT/evidence-progress/window-reader-provider"


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def clean_log(name, destination):
    text = (ROOT / ".local" / name).read_text(encoding="utf-8")
    destination.write_text("\n".join(line for line in text.splitlines() if not any(
        value in line for value in ["LNK4099", "libopenssl_sys", "linker stdout:"])) + "\n", encoding="utf-8")
    return text


def main():
    assert not OUT.exists(), "Evidence is frozen; use a new increment."
    original = ROOT / "artifacts/agent/window-reader/observed.json"
    value = json.loads(original.read_text(encoding="utf-8"))
    assert value["complete"] and len(value["checks"]) == 8 and all(c["passed"] for c in value["checks"])
    assert value["actual_model_requests"] == 0 and not value["whole_card_accepted"]
    assert value["observed_helpers_still_running_after_owner_exit"] == []
    assert value["actual_kernel_process_handles"] > 0
    assert value["cancelled_model_processes_exited_at_return"] >= 2
    assert value["public_source"]["sha256"] == sha(ROOT / value["public_source"]["file"])
    results = [r["result"] for r in value["readings"] if r["operation"] == "ocr_read" and r["result"]["ok"]]
    assert len(results) == 34
    models = set()
    images = {}
    for result in results:
        source, document = result["source"], result["document"]
        assert source["purpose"] == "this_run" and source["use_scope"]["kind"] == "run_only"
        assert document["window"] == value["identity"]["lease"]
        image = Path(result["image_file"])
        digest = sha(image)
        assert source["content_sha256"] == document["image_sha256"] == digest
        text = "\n".join(block["text"] for block in document["blocks"])
        assert "200.00" in text and "FancyZones" in text
        assert not any(marker in text for marker in ["PASSWORD_PRIVATE_SENTINEL", "CONTROL_PRIVATE_SENTINEL", "OFFSCREEN_PRIVATE_SENTINEL"])
        models.add(document["model_identity"])
        images[digest] = image
        result["image_file"] = "images/" + digest + ".png"
    assert len(models) == 1
    assert value["read_latency_ms"]["samples"] == 30
    actual = sorted(r["elapsed_ms"] for r in value["readings"] if r["operation"] == "ocr_read" and r["result"]["ok"])[-1]
    assert actual >= value["read_latency_ms"]["p95"]
    OUT.mkdir(parents=True)
    (OUT / "images").mkdir()
    for digest, image in images.items():
        shutil.copyfile(image, OUT / "images" / (digest + ".png"))
    write(OUT / "native.json", value)
    tests = clean_log("1117-agent-window-final-tests.log", OUT / "rust-tests.log")
    rows = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored", tests)
    assert rows and sum(int(row[0]) for row in rows) == 16
    assert sum(int(row[2]) for row in rows) == 2 and all(int(row[1]) == 0 for row in rows)
    assert "Finished `dev` profile" in clean_log("1117-agent-window-clippy.log", OUT / "clippy.log")
    assert "Finished `dev` profile" in clean_log("1117-agent-window-request-stage-build.log", OUT / "build.log")
    clean_log("1117-agent-window-reader-owner-verified-native.log", OUT / "native-tests.log")
    for original_name, target in {
        "1117-agent-window-reader-native.log": "initial-empty-uia.log",
        "1117-agent-window-ocr-build.log": "initial-missing-import.log",
        "1117-agent-window-reader-ocr-native.log": "initial-resident-host-assertion.log",
        "1117-agent-window-reader-final-native.log": "initial-before-inference-cancel.log",
        "1117-agent-window-reader-request-stage-native.log": "initial-console-tail-assertion.log",
        "1117-agent-window-reader-verified-native.log": "initial-owner-console-lifetime.log",
    }.items():
        clean_log(original_name, OUT / target)
    for name in ["initial-empty-uia", "initial-resident-host-assertion", "pre-inference-cancel", "console-exit-tail", "owner-console-lifetime"]:
        file = ROOT / ".local" / ("1117-agent-window-reader-" + name + ".json")
        failed = json.loads(file.read_text(encoding="utf-8"))
        summary = {k: v for k, v in failed.items() if k not in ["readings", "resources"]}
        summary["last_readings"] = failed["readings"][-3:]
        summary["original_report_sha256"] = sha(file)
        write(OUT / (name + ".json"), summary)
    sources = [
        "crates/capture-screen-windows/src/native.rs", "crates/capture-screen-windows/src/lib.rs",
        "crates/capture-screen-windows/src/uia.rs", "crates/capture-screen-windows/src/window_text_client.rs",
        "crates/capture-screen-windows/src/run_only_reader.rs", "crates/capture-screen-windows/src/bin/window-text-worker.rs",
        "crates/capture-screen-windows/src/worker_client.rs", "crates/capture-screen-windows/src/text_parser.rs",
        "crates/capture-screen-windows/tests/native_identity.rs", "crates/capture-screen-windows/examples/window-reader.rs",
        "crates/model-gateway/src/job_provider.rs", "crates/model-gateway/src/local_provider.rs",
        "evals/modules/AGT/window-reader-native.py", "specs/screen/agent-window-reader.md",
        "tools/build/record-window-reader.py", "Cargo.lock",
    ]
    write(OUT / "source-sha256.json", {p: sha(ROOT / p) for p in sources})
    operations = {r["operation"]: r["elapsed_ms"] for r in value["readings"] if r["operation"] in ["cancel_read", "timeout_read", "ocr_cancel", "ocr_revoke_after_parse"]}
    metrics = {
        "recorded_at": datetime.now().astimezone().isoformat(), "task": "AGT-004", "provider": "SCR",
        "rust_tests_passed": 16, "rust_ignored_not_rerun": 2, "actual_native_checks": 8,
        "actual_successful_WGC_local_OCR_reads": len(results), "warm_benchmark": value["read_latency_ms"],
        "initial_cold_read_ms": value["initial_cold_read_elapsed_ms"], "local_ocr_model_identity": next(iter(models)),
        "cancel_and_timeout_whole_operation_ms": operations,
        "bridge_peak_rss_bytes": value["parent_peak_rss"], "max_single_child_peak_rss_bytes": value["helper_peak_rss"],
        "actual_kernel_process_handles": value["actual_kernel_process_handles"], "children_alive_after_owner_exit": 0,
        "cancelled_model_processes_exited_at_return": value["cancelled_model_processes_exited_at_return"],
        "retained_original_owner_console_count": value["retained_original_owner_console_count"],
        "public_source": value["public_source"], "authored_controls": True,
        "native_report_original_sha256": sha(original),
        "binary_sha256": {name: sha(ROOT / path) for name, path in {
            "uia": "target/debug/window-text-worker.exe", "capture": "target/debug/screen-worker.exe", "bridge": "target/debug/examples/window-reader.exe"}.items()},
        "default_pi_consumer_integrated": False, "actual_agent_model_requests": 0,
        "whole_card_accepted": False, "MVP_complete": False,
        "limits": [
            "One genuine MIT document plus authored amount/password/hidden/offscreen controls, in two owned Win32 windows of the same fixture process.",
            "Thirty repeated warm reads of one viewport, one separate cold read, debug build and process-monitor overhead; no generalized OCR accuracy or latency SLA.",
            "RSS is bridge and maximum individual child, not the complete desktop process group, committed memory or GPU memory.",
            "UIA returned an explicit capability gap and is not the verified text path; actual reading uses WGC and the fixed local OCR provider.",
            "Input-ready progress starts cancellation after PNG decode/request construction, without claiming the exact GPU start or pure stop latency.",
            "The original owner console predates helper calls and exits with the bridge; shared OCR remains warm between normal reads.",
            "This provider has no SourceStore/RET publication. Default Pi, native selection/egress consent and computer/browser operations remain to be implemented and verified."
        ]
    }
    write(OUT / "metrics.json", metrics)
    print(json.dumps({"frozen": str(OUT.relative_to(ROOT)), "native_checks": 8, "successful_reads": len(results), "warm_p95_ms": value["read_latency_ms"]["p95"]}, ensure_ascii=False))


if __name__ == "__main__":
    main()
