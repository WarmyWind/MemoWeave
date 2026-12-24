---
name: memoweave-release-verify
description: >-
  Use this skill when building, verifying, packaging, or publishing a MemoWeave
  Windows Desktop (Full + Slim NSIS) and/or Android Companion release.
---

# MemoWeave Release & Verification Runbook

## 1. Pre-Build Engineering Gate

Run all automated checks before building release installers:

1. Full regression gate:
   `python tools/test/regression_gate.py --full --json-out .local/gate-release.json`
2. Android unit tests & release lint (when `apps/android` or `crates/sync` changed):
   `python tools/build/run.py gradle -p apps/android testDebugUnitTest lintVitalRelease --no-daemon`
3. Verify `Cargo.lock` is unmodified unless an explicit dependency update was approved.
4. Verify worker checksum pins match if `workers/import/worker.py` or `workers/execution/*` changed.

## 2. Version Alignment Check

Confirm version bump consistency before bundling:
- Desktop: `apps/windows/src-tauri/tauri.conf.json` (`version`)
- Android: `apps/android/app/build.gradle.kts` (`versionCode`, `versionName`)

## 3. Build & Package

- Windows Desktop: build both Slim and Full NSIS installers via `tools/release/windows_bundle.py`, ensuring `packaging/windows-uninstall-cleanup.nsh` is included in both.
- Android Companion: build slim `arm64-v8a` release APK with `-PmemoweaveSlimAbi=true assembleRelease`.
- Generate unified release feed (`latest.json`) with `tools/release/generate_release_feed.py` using ASCII-safe asset filenames and Ed25519 signatures (never commit private keys).

## 4. Real-Install & Uninstall Verification

1. Silently install the newly built Desktop installer and verify `ProductVersion` and extracted icon.
2. Launch with an isolated test profile; capture Light & Dark screenshots (`1360x920`, `1024x720`) and confirm `0` JS console errors and `0` runtime `.pyc` files.
3. Verify updater online check and mirror fallback behavior cleanly (`0` false errors).
4. Whenever NSIS scripts or installer packaging change, verify sandboxed uninstall across all three modes (`delete_data`, `keep_data`, `update_mode`).
5. On Android (when updated), install the release APK over existing install (`adb install -r`) and confirm zero startup crashes and live LAN sync.

## 5. Publish Hygiene

- Confirm zero secrets, private paths, or personal test data in tracked files (`git status`, `git diff --cached`).
- Publish release assets via `tools/release/publish_github_release.py` and verify every uploaded asset size/SHA-256 matches `latest.json`.
- Update `docs/CURRENT_STATE.md` with the new baseline versions and any new ADR in `docs/ADR/README.md`.
