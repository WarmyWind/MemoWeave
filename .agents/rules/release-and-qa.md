---
trigger: model_decision
description: Packaging, release feed, mirror acceleration, Ed25519 signing, and black-box QA verification rules for MemoWeave.
---

# MemoWeave Release, Packaging & QA Rules

Apply these constraints whenever modifying `packaging/**`, `tools/release/**`, `tools/test/**`, `.github/workflows/**`, or running verification/release loops.

## 1. Dual-Channel Packaging & Uninstall Hygiene
- Desktop releases maintain both **Full** (offline models + runtimes) and **Slim** (on-demand component downloads) NSIS installers; both MUST include `packaging/windows-uninstall-cleanup.nsh`.
- All GitHub Release asset filenames must be ASCII-safe (`MemoWeave_<ver>_x64-setup.exe`, `MemoWeave_<ver>_x64-slim-setup.exe`, `MemoWeave_<ver>_android-arm64-v8a.apk`, `latest.json`) to avoid URL encoding / filename mangling.
- Never commit private Ed25519/minisign keys or set `installMode` away from `"passive"` in `packaging/windows-updater.json`.
- Update & slim-component downloads preserve signature/SHA-256 verification even when routed through China mainland acceleration mirrors (`packaging/mirrors.json`).

## 2. Engineering Gate Before Packaging
- Run `python tools/test/regression_gate.py --full` (must pass 100% with zero skipped failures), plus Android unit tests if `apps/android` or `crates/sync` changed.
- Never claim verification passed unless the actual command succeeded after the final edit.

## 3. Black-Box Real-Install QA Discipline
- Always verify against **genuinely installed** artifacts (installed Desktop binary and physical/emulator Android APK), never dev-mode mocks or direct internal IPC shortcuts.
- Separate QA into three independent roles to eliminate confirmation bias:
  1. **Code Reviewer (diff-focused)**: Reviews `git diff` + callers for concurrency, security, edge cases, and regressions before packaging.
  2. **Regression QA**: Verifies every targeted fix from the current batch with real screenshots/logs/recordings.
  3. **Cold Exploratory QA**: Starts with a fresh context and **without reading the change list**, executing end-to-end daily user workflows to uncover unknown-unknown defects.
- Always audit after QA teardown: zero lingering `memoweave*` processes, live user DB untouched, test device screen-stay-on restored to off.
