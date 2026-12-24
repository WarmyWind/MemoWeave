"""Read-only environment check. Never installs tools, downloads models, or reads auth."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]


def executable(name, extra=()):
    pinned = next((str(p) for p in extra if p.is_file()), None)
    if pinned:
        return pinned
    found = shutil.which(name)
    if found:
        return found
    return next((str(p) for p in extra if p.is_file()), None)


def run(argv):
    try:
        p = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=20)
        return {"ok": p.returncode == 0, "exit_code": p.returncode, "version": (p.stdout or p.stderr).strip().splitlines()[:2]}
    except (OSError, subprocess.TimeoutExpired) as exc:
        return {"ok": False, "error": type(exc).__name__}


def collect(extra_path=None, project_root=ROOT):
    tools = project_root / ".tools"
    searches = {
        "cargo": [Path(os.environ.get("USERPROFILE", "")) / ".cargo/bin/cargo.exe"],
        "node": [], "npm": [], "python": [Path(sys.executable)],
        "git": [tools / "mingit/cmd/git.exe"],
        "java": list((tools / "jdk").glob("*/bin/java.exe")),
        "adb": [tools / "android-sdk/platform-tools/adb.exe"],
        "emulator": [tools / "android-sdk/emulator/emulator.exe"],
        "codex": [],
    }
    if extra_path is not None:
        searches = {name: [] for name in searches}
    result = {}
    for name, candidates in searches.items():
        path = shutil.which(name, path=extra_path) if extra_path is not None else executable(name, candidates)
        entry = {"available": path is not None, "path": path}
        if path:
            args = [path, "-version" if name == "java" else "--version"]
            if name == "adb": args = [path, "version"]
            entry.update(run(args))
        else:
            entry["reason"] = "not_found"
        result[name] = entry
    vswhere = Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)")) / "Microsoft Visual Studio/Installer/vswhere.exe"
    instances = []
    if extra_path is None and vswhere.is_file():
        try:
            instances = json.loads(subprocess.check_output([str(vswhere), "-products", "*", "-format", "json"], encoding="utf-8", timeout=15))
        except (ValueError, OSError, subprocess.SubprocessError):
            pass
    portable = list((tools / "portable-toolchain/msvc/VC/Tools/MSVC").glob("*/bin/Hostx64/x64/cl.exe")) if extra_path is None else []
    result["msvc"] = {"available": bool(instances or portable), "portable": [str(p) for p in portable], "instances": [{"path": i.get("installationPath"), "version": i.get("installationVersion")} for i in instances]}
    result["models"] = {"available": bool(list((project_root / "data/models").glob("*/manifest.json"))) if (project_root / "data/models").exists() else False, "reason": "registered_local_manifests_only"}
    return {"schema_version": 1, "collected_at_unix": time.time(), "platform": "Windows" if sys.platform == "win32" else sys.platform, "tools": result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--path", help="Test explicit PATH without installing anything")
    args = parser.parse_args()
    report = collect(args.path)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    raise SystemExit(main())
