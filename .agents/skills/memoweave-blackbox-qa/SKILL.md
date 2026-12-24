---
name: memoweave-blackbox-qa
description: >-
  Use this skill when running end-to-end UI/UX or functional black-box QA,
  code-review gating, or exploratory verification for MemoWeave across Windows
  Desktop and Android Companion.
---

# MemoWeave Four-Role Black-Box QA Protocol

Use this workflow to avoid single-session confirmation bias and catch both targeted regressions and unknown-unknown defects.

## Roles (Strict Context Isolation)

1. **Diff Code Reviewer (Pre-Build Gate, Read-Only)**
   - Inspect only the current `git diff` and directly affected call chains.
   - Check for: lock ordering / deadlocks, SQLite transaction safety, UTF-8 string slicing panics, security/auth bypasses, silent error swallowing, missing `AppControlRegistry` mappings, CSS z-index/overflow regressions, and `.pyc` leaks.
   - Must report `PASS` or concrete `file:line` blockers before packaging begins.

2. **Regression QA (Targeted Verification)**
   - Given the exact acceptance checklist for the current milestone.
   - Tests exclusively against the freshly installed Windows NSIS binary and installed Android APK using an **isolated test profile** (never `%LOCALAPPDATA%\MemoWeave\profiles\default\main.db`).
   - Collects objective evidence: screenshots (`1360x920` and `1024x720`, Light & Dark), console error count (`0`), cold-restart persistence proof, and Android `logcat` crash count (`0`).

3. **Cold Exploratory QA — UI/UX & Functional (Zero Prior Context)**
   - **CRITICAL**: Do NOT pass `iteration_log.md` or the recent fix list to this agent.
   - Instruct it to act as a demanding real-world knowledge worker using MemoWeave cold across a full workday scenario:
     - Capture (proactive VAD + manual stop + voice bookmarks + offline Android -> LAN reconnect sync)
     - Folder import (dirty/mixed-date folder, cancel path, failed/partial retry)
     - Knowledge Graph (Core Hub landing, Ego expansion, multi-select/drag/undo, cluster collapse, shortest path, export)
     - Chat (New Chat hygiene, 60fps streaming, Scheme 2A trace collapse, citation open/reveal, NL app control, failed turn retry)
     - Settings (search, sub-menus, appearance Light/Dark, close-to-tray, updater check, feedback modal)
   - Must grade findings `P0` / `P1` / `P2` / `P3` with exact reproduction steps and visual/log attachments.

## Mandatory Teardown Audit

Before concluding any QA round, verify and report:
1. Live user profile DB (`%LOCALAPPDATA%\MemoWeave\profiles\default\main.db`) checksum & mtime untouched.
2. Zero lingering `memoweave-desktop.exe` or orphaned worker processes.
3. Zero runtime `.pyc` files generated inside the installed app directory.
4. Physical Android test device (if connected via `adb`) has `stay_on_while_plugged_in` restored to `0` and system dark-mode setting restored.
