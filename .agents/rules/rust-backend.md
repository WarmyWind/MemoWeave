---
trigger: model_decision
description: Rust backend, SQLite storage, retrieval, ingestion, AI AppControlRegistry, and Python/Node worker engineering rules for MemoWeave.
---

# MemoWeave Rust Backend & Worker Rules

Apply these constraints whenever modifying `crates/**`, `apps/windows/src-tauri/**`, `workers/**`, or `specs/**`.

## 1. Workspace & Compilation
- Always run Cargo via `python tools/build/run.py cargo ... --locked` so the portable MSVC/SDK/Perl toolchain is configured cleanly.
- Never silently drop failing tests from `tools/test/regression_gate.py`. Any new test module in `crates/` must run automatically under `cargo test --locked --workspace`.
- Keep Rust modules focused: avoid adding new subsystems onto existing large files (`folder_organizer.rs`, `kb_store.rs`, `desktop_pi.rs`, `lib.rs`); extract cohesive submodules with clear boundaries.

## 2. Database & Migrations
- SQLite uses `rusqlite` with `bundled-sqlcipher-vendored-openssl`. Every schema migration must be additive, idempotent, and safe across multi-version jumps (e.g., upgrading an older profile DB directly to the latest schema).
- Never hold SQLite write locks across network I/O, model inference, or UI waits.
- Validate UTF-8 char boundaries when slicing strings for previews, logs, or titles (never slice Chinese strings by raw byte offset).

## 3. AI App Control & Security Boundaries
- Follow `docs/AI_APP_CONTROL_CONTRACT.md` strictly: every new user-facing `DesktopAction` must either map to `AppControlRegistry` (preserving 100% FC vs MCP JSON Schema parity) or be explicitly classified in `app_control_coverage_tests.rs`.
- Loopback HTTP bridges must bind `127.0.0.1:0` only, enforce constant-time Bearer token auth, cap request body sizes, reject non-loopback/malicious Host/Origin patterns, and clean up discovery files on shutdown/drop.
- Never interpolate user-controlled strings into shell commands; always pass argument arrays.
- Every Python subprocess spawned from Rust must set `PYTHONDONTWRITEBYTECODE=1` and pass `-B`.

## 4. Retrieval, Temporal Anchoring & Audio Pipeline
- Imported documents and folder-organized KG nodes must preserve original file dates (`mtime` / filename period); recency queries ("近期工作") must not surface historical archive imports as current work.
- Audio capture shutdown must flush tail buffers gracefully (`saved_audio_only` fallback if ASR is unavailable) and emit live `memoweave-audio-activity` + `topics_changed` updates.
- Voice bookmarks must correlate strictly by `recording_started_ms` + time span (stage pending bookmarks if transcription has not landed yet).
- When modifying `workers/import/worker.py` or `workers/execution/*`, sync checksum pins (`specs/ingestion/import-runtime.json`, staged worker manifests) and run Python unit tests.
