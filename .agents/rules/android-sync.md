---
trigger: model_decision
description: Android companion Kotlin/Compose UI, offline VAD recording, LAN E2EE sync, and in-app updater rules.
---

# MemoWeave Android Companion & Multi-Device Sync Rules

Apply these constraints whenever modifying `apps/android/**`, `crates/sync/**`, or `specs/sync/**`.

## 1. Offline-First Recording & Perception
- Android recording (`minSdk = 31`) MUST work fully offline: foreground service, adaptive noise-floor proactive VAD (`ProactiveVadTracker` + `AudioSensitivity`), 800ms pre-roll, short-noise filtering, BT/external mic routing (`AudioInputRouter`), Quick Settings Tile, Home Screen Widget, and in-recording Voice Bookmarks.
- Audio uploads must always land before (or correlate deterministically via `recording_started_ms` + span with) voice bookmarks so offline bookmarks never mis-attach to an earlier recording.
- Opt-in Biometric/PIN App Lock and downloadable checksum-verified INT8 ONNX ASR must keep zero unnecessary heavy Gradle dependencies.

## 2. LAN Pairing & Hands-Off Auto-Sync
- Pairing supports offline CameraX + ZXing QR scan and 6-digit short sync code (one-shot auto-approve, persistent sync authority without 60-minute expiry).
- Re-pairing with the same desktop `host_device_id` must cleanly reset stale control/receipt baselines (`ReceiptLedger.bindPrimary`).
- On LAN/Wi-Fi reconnect, `LanReconnectMonitor` + `UnifiedSyncOrchestrator.syncAllWithDesktop()` must automatically flush pending offline recordings, offline notes, voice bookmarks, and receipts.
- Never show misleading green "connected/synced" status when Desktop LAN listener is stopped/unreachable or sync failed; surface honest amber offline/pending copy without raw exception messages.

## 3. UI & Build Hygiene
- Match Desktop **Precision Aero** Light Pearl & Dark Obsidian palette in `MemoWeaveTheme.kt`, keeping `ThemeContrastTest` passing WCAG 2.1 contrast rules.
- Keep Home chrome minimal (single filter row, M3 FAB `+`, top-bar search) and keep `电脑连接与同步` prominent at the top of `收音与连接`.
- Build slim release APKs targeting `arm64-v8a` (`-PmemoweaveSlimAbi=true`) via `python tools/build/run.py gradle -p apps/android ...`, and verify `testDebugUnitTest` + `lintVitalRelease`.
- In-app updater (`AppUpdateChecker` / `AppUpdateManager`) reads `platforms["android-arm64-v8a"]` from unified `latest.json` (with mirror fallback and SHA-256 verification) so Desktop-only releases never false-trigger Android.
