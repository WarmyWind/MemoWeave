# MemoWeave (织记) — Project Engineering Rules & Invariants

> Single source of truth for all coding, review, QA, and release sessions in this repository.
> Keep this file concise, evergreen, and open-source clean (no personal paths, private LAN IPs, passwords, or tokens).

## 1. Project Overview & Tech Stack

MemoWeave (织记) is a local-first, privacy-preserving dual-platform AI memory & knowledge workspace:
- **Windows Desktop (`apps/windows`)**: Tauri v2 + Rust 2024 workspace (25 crates under `crates/`) + React 19 / TypeScript / Vite 6 frontend, bundling 5 SHA-256 verified local AI models (`vad`, `asr`, `ocr`, `embedding`, `speaker`) and local Python/Node execution/import/inference workers (`workers/`).
- **Android Companion (`apps/android`)**: Kotlin + Jetpack Compose (`org.memoweave.app`, `minSdk = 31`, `targetSdk = 35`), offline-first proactive VAD recording, voice bookmarks, and E2EE LAN auto-sync with Desktop.
- **Current Architecture & State Snapshot**: Read [docs/CURRENT_STATE.md](docs/CURRENT_STATE.md) and [docs/ADR/README.md](docs/ADR/README.md) before making architectural changes.

## 2. Non-Negotiable Safety & Asset Protection Invariants

1. **NEVER touch live user data**: Never modify, overwrite, migrate in-place, or delete `%LOCALAPPDATA%\MemoWeave\profiles\default\main.db` or any real user profile directory during development, testing, or QA. Always use isolated temporary profiles/data roots.
2. **NEVER modify `Cargo.lock` unexpectedly**: Run Cargo with `--locked` (`python tools/build/run.py cargo ... --locked`). Do not upgrade or add Rust crates unless explicitly approved.
3. **NEVER bundle forbidden external harnesses**: `pi-coding-agent` and `hermes.exe` must never be bundled in `workers/agent`, `packaging`, or `apps/windows/src-tauri` (enforced by `tools/test/regression_gate.py`).
4. **Zero runtime `.pyc` pollution**: Every Rust spawner that invokes Python MUST pass `PYTHONDONTWRITEBYTECODE=1` and `-B`.
5. **Zero PII / secrets in tracked files**: Never commit private folder paths, LAN IPs, API keys, PATs, signing private keys, or device passcodes to tracked source, tests, docs, or `.agents/`.
6. **Never modify user-owned source folders**: Folder organization and Watched Folders are strictly read-only on disk; all PARA/project modeling lives exclusively inside MemoWeave's database/graph.

## 3. Core Product & Architecture Invariants (Do Not Regress)

1. **AI App Control Single Source of Truth**: Every user-facing `DesktopAction` MUST be registered once in `crates/app-runtime/src/app_control_registry.rs` (dual-track parity across built-in Pi Function Calling and loopback HTTP MCP bridge) or explicitly classified in `app_control_coverage_tests.rs` (zero `_ =>` wildcard). See [docs/AI_APP_CONTROL_CONTRACT.md](docs/AI_APP_CONTROL_CONTRACT.md).
2. **Local MCP Bridge Security**: Default OFF, bound strictly to `127.0.0.1:0`, constant-time 64-hex Bearer token, raw token never crosses WebView IPC, bridge discovery file deleted on disable/drop.
3. **Emergency Stop Iron Rule**: All mutating / high-risk capture and agent actions must immediately obey global emergency stop (`controls.blocked()`), and pausing/stopping must never deadlock audio or memory gates.
4. **Dual-Platform Proactive Perception (VAD)**: Both Windows Desktop and Android Companion support automatic speech-triggered recording (Silero VAD + adaptive ambient noise floor + short-noise filtering + graceful stop tail-flush) without requiring manual start.
5. **File-Date Temporal Fidelity**: Folder-imported documents and knowledge nodes MUST anchor to real file modification/document dates (`mtime` / filename period), never polluting "Today" timelines or recency queries.
6. **Calm, Anxiety-Free UX ("Precision Aero")**:
   - Never use aggressive crimson red for non-fatal states (pending organization, unconfigured CLI, idle stop, soft warnings); use calm neutral or warm amber.
   - Zero engineering jargon in user-facing Chinese UI (avoid `落盘`, `削波`, `VAD`, `ASR`, `有缺口`, raw exception strings).
   - Keep Settings clean and simplified; infrequently used/diagnostic toggles live under the collapsed-by-default 「进阶与开发者选项」 group.
   - Graph defaults to Core Hub View with progressive Ego-Centered expansion (no hairball landing); Chat defaults to a clean New Chat view on nav/engine switch, with 60fps smooth streaming and Scheme 2A auto-collapsing execution traces.
7. **Dual-Channel Release Integrity**: Windows builds produce both Slim and Full NSIS installers (`packaging/windows-uninstall-cleanup.nsh` wired into both), Android builds `arm64-v8a` release APK, and `latest.json` uses ASCII-safe asset names with Ed25519 signature verification and mirror fallback (`packaging/mirrors.json`).

## 4. Build, Test & Verification Commands

- **Rust/Gradle portable toolchain wrapper** (always use on Windows):
  - `python tools/build/run.py cargo check --locked --workspace --tests`
  - `python tools/build/run.py cargo test --locked --workspace`
- **Full engineering regression gate**:
  - `python tools/test/regression_gate.py --quick`
  - `python tools/test/regression_gate.py --full --json-out .local/gate-report.json`
- **Windows frontend**:
  - `npm --prefix apps/windows run build`
  - `node --test apps/windows/tests/*.test.mjs`
- **Android unit tests**:
  - `python tools/build/run.py gradle -p apps/android testDebugUnitTest --no-daemon`

## 5. Modular Rules & Runbook Skills

Load domain-specific guidance as needed:
- Rules (`.agents/rules/`): `rust-backend.md`, `desktop-ui-precision-aero.md`, `android-sync.md`, `release-and-qa.md`
- Skills (`.agents/skills/`): `memoweave-blackbox-qa`, `memoweave-release-verify`, `memoweave-kb-eval`
- Local-only state & ADRs: `docs/CURRENT_STATE.md`, `docs/ADR/README.md`, `docs/architecture/`
