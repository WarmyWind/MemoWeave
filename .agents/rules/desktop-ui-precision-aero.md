---
trigger: model_decision
description: Windows desktop React/CSS UI, Precision Aero visual language, Knowledge Graph UX, Chat UX, and Settings layout rules.
---

# MemoWeave Desktop UI & Precision Aero Rules

Apply these constraints whenever modifying `apps/windows/src/**` or `apps/windows/tests/**`.

## 1. Visual Language — Precision Aero
- Maintain equal visual polish across **Light Pearl** and **Dark Obsidian** themes (WCAG AA contrast >= 4.5:1 for text).
- Brand palette: **织靛青** (`#3B66F5` / `#2F5BE8` Indigo-Azure + `#0D9488` / `#2DD4BF` Weave Teal).
- Motion: critically-damped springs (`220–280ms`, `cubic-bezier(0.22, 1, 0.36, 1)`), GPU-composited sliding indicators (`useSlidingIndicator`), and `prefers-reduced-motion` safety.
- Living Voice Companion aura rim (`2.5px` top rim) MUST be `opacity: 0` (100% invisible) when idle; visible only during active recording or filing celebration.
- App icon follows the approved **White Porcelain A (`白瓷 A`)** emblem (`tools/build/prepare-desktop-icon.py`).

## 2. Calm, Anxiety-Free Copy & Color
- Non-fatal states (pending organization `待整理`, unconfigured external CLI, idle stop, partial import `部分提取`, soft retryable notices) MUST use neutral or warm-amber styling — **never** harsh crimson red.
- Never leak raw engineering terms (`落盘`, `削波`, `VAD`, `ASR`, `有缺口`, raw HTTP/JSON error payloads) into default user-facing labels.

## 3. Navigation, Layout & Window Ergonomics
- Keep the ChatGPT-style unified left sidebar (`244px`) hosting primary routes + inline `历史对话` + bottom-left `CaptureHubPopover` / `NotificationCenter` / Settings trigger (feedback lives inside Settings, not cluttering the bottom-left rail).
- Isolate `data-tauri-drag-region` onto non-interactive spacers so toolbar buttons (especially `+ 新会话`) never lose clicks.
- Verify responsive layout cleanly at both `1360x920` and `1024x720`, including when right-hand drawers (`SourcesDrawer`, `GraphInspectorDrawer`) are open — zero horizontal overflow or wrapped toolbar buttons.
- Hidden overlays / Sonner toasts must never retain `pointer-events: auto` or z-index above active modal dialogs.

## 4. Feature-Specific UX Invariants
- **Chat**: Clicking `对话` or switching engines lands on a clean New Chat view; failed/stopped turns persist in `历史对话` with in-place retry (reusing session ID, no duplicate entries); live turns stream smoothly at 60fps (`smoothStreamReveal.ts`) while restored history renders instantaneously; execution traces follow **Scheme 2A** (compact single-line while running, auto-collapsed when done, expandable Chinese action/query/hit details).
- **Graph**: Default landing is Core Hub View (`<= 14` hubs when `> 12` nodes); double-click enters Ego-Centered Expansion (`1 跳 | 2 跳` + breadcrumb + `返回核心枢纽`); all edge labels localized in Chinese; supports marquee/Ctrl multi-select, multi-node unison drag, undo/redo, cluster collapse, shortest-path highlight, and SVG/2x PNG visual export.
- **Settings**: Preserve simplified daily grouping with single-row top switcher and search; infrequently used/developer/diagnostic controls stay under collapsed-by-default 「进阶与开发者选项」.
- **Local Folder Import**: Always pick the folder FIRST (`PickLocalFolder`) before switching to Chat; cancelling the dialog must be a clean no-op on the current page.
