# Otto — Extra Features & Post-v0.1.0 Roadmap

> **Status:** **Proposal / Backlog** (not yet authorized for implementation).  
> Authoritative work-package status lives in [ROADMAP.md](ROADMAP.md). Implemented functionality is documented in [FEATURES.md](FEATURES.md).

This document captures and technically reviews an outside product/architecture assessment of Otto, turning the recommendations into a structured, prioritized backlog while preserving Otto's core principles: **lightweight native Win32, offline, no telemetry, no admin rights, no global keyboard/mouse hooks, and zero bloat.**

---

## Technical Review Summary (Outside Opinion vs. Codebase)

The outside assessment is strong and well-aligned with Otto's philosophy ("OP Auto Clicker's simplicity + AutoHotkey's flexibility + PowerToys' lightweight feel"). Every major gap it flagged in Section 10 was checked against the current source code:

| Finding | Verified in Codebase? | Technical Notes |
| --- | --- | --- |
| Sequence mode implemented in library, not wired into app | **Confirmed** | `src/scheduler/sequence.rs` exists & is tested; `src/ui/win.rs` only runs `IntervalPlan`. |
| Scheduled mode implemented in library, not wired into app | **Confirmed** | `src/scheduler/schedule.rs` exists & is tested; not yet wired into `EngineHandle` / UI. |
| Mode dropdown advertises `Sequence` and `Schedule` before live wiring | **Confirmed** | `SAMPLE_MODES` in `src/ui/model.rs` displays all three modes in the combo box. |
| `WTSRegisterSessionNotification` not subscribed | **Confirmed** | `WM_WTSSESSION_CHANGE` is handled in `src/ui/win.rs`, but no registration call exists (deferred to avoid adding `Win32_System_RemoteDesktop`). |
| No dedicated `Recover` UI control | **Confirmed** | `AppController::recover()` / `EngineHandle::recover()` exist; no button wired in `src/ui/win.rs`. |
| `rename_profile` not exposed in UI | **Confirmed** | Exists in `ProfileStore::rename_profile`, not exposed in `src/ui/win.rs`. |
| `New Prof` name collision bug (`Profile 2` already exists) | **Confirmed** | `ID_BTN_NEW_PROF` in `src/ui/win.rs` computes `next_n = profiles.len() + 1`. After deleting earlier profiles so only `"Profile 2"` remains, `len() + 1 == 2` and creation fails with `[ERROR] A profile named 'Profile 2' already exists.`. Fix by finding the first unused `"Profile N"` (case-insensitive). |
| Standalone & right-sided modifiers incomplete in UI | **Confirmed** | Core `KeyChord` supports all 8 left/right modifiers & standalone presses; UI editor only exposes 4 generic checkboxes (`Ctrl`, `Shift`, `Alt`, `Win` mapped to `Left*`). |
| Deleting a referenced action converts dependents to `Interval` | **Confirmed** | `AppController::remove_action` resets direct dependents to `ActionTrigger::Interval` (1 s if zero) with a warning. **Should change** to invalidating the dependency and blocking `Start` until fixed, to avoid unintended repeating input. |
| `normalize_virtual_desktop` clamps out-of-bounds coordinates | **Confirmed** | `src/input/win/mouse_math.rs` clamps to `[min, max]` before scaling. Should verify invalid/disconnected targets are rejected upstream before reaching `WinMouseSink` so clamping never causes unintended edge clicks. |
| Config `.bak` + rename crash recovery | **Review candidate** | `save_atomic` moves `config.json` → `config.json.bak` then renames `.tmp` → `config.json`. If the process crashes between the two renames, `load_store` should also detect and recover from a lingering `.bak` file. |
| `ShutdownComplete` → `join()` boundedness | **Review candidate** | Very small window between sending `ShutdownComplete` and thread return; acceptable in practice, though worth documenting in the security review. |

### Principles & Privacy Guardrails for Proposed Features
Before adopting any item below, check it against Otto's existing contracts ([AGENTS.md](AGENTS.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)):
- **Text typing (Unicode):** If added, `ActivityLog` **must never** log the typed text itself (e.g., log `"Typed text (12 chars)"`, not the string), preserving the privacy rule in `AGENTS.md`.
- **Single-instance protection:** Use a named Win32 mutex (e.g. `CreateMutexW`)—lightweight, no new crate needed.
- **Foreground application targeting:** Prefer polling/checking `GetForegroundWindow()` + process ID/image name right before dispatch—no global hooks required.
- **User inactivity trigger:** Use Win32 `GetLastInputInfo`—requires no global keyboard/mouse hooks.
- **Keep computer awake:** Use `SetThreadExecutionState`—cleared automatically on stop/exit.
- **Macro recording, UI Automation, pixel-color conditions, controller support:** High complexity and deliberate scope expansions; defer strictly past core v0.1–v0.4 unless separately authorized.

---

## 1. Confirmed Review Findings & Pre-v0.1.0 Fixes

Complete the existing product before adding new features:

| ID | Item | Priority | Status | Notes |
| --- | --- | --- | --- | --- |
| FIX-1 | Wire `Sequence` mode end-to-end (engine + UI) | Critical | **Complete** | Connects `scheduler::sequence` to `EngineHandle` and UI mode selector. |
| FIX-2 | Wire `Scheduled` mode end-to-end (engine + UI) | Critical | **Complete** | Connects `scheduler::schedule` to `EngineHandle`, `WinWallClock`, and UI mode selector. |
| FIX-3 | Subscribe to `WTSRegisterSessionNotification` | Critical | **Complete** | Added `Win32_System_RemoteDesktop` + RAII `SessionNotificationGuard`. |
| FIX-4 | Add `Recover` button in UI when `Phase::Faulted` | High | **Complete** | Exposes existing `AppController::recover()`. |
| FIX-5 | Expose `Rename` profile button/dialog in UI | Medium | **Complete** | Exposes existing `ProfileStore::rename_profile()`. |
| FIX-11 | Fix `New Prof` auto-naming collision bug | High | **Complete** | `AppController::next_unused_profile_name()` picks lowest unused `Profile N` (case-insensitive). |
| FIX-6 | Expose left/right and standalone modifiers in UI editor | High | **Complete** | `[Off | L | R]` combos + `(Modifier only)` entry in Key combo. |
| FIX-7 | Guard `remove_action` from silently creating repeating interval actions | High | **Complete** | Marks direct dependents `ActionTrigger::Broken` and blocks `Start`. |
| FIX-8 | Upstream bounds check before `WinMouseSink` clamping | High | **Complete** | `validate_point_in_bounds` rejects out-of-bounds `MoveTo`. |
| FIX-9 | Recover lingering `config.json.bak` on startup after crash mid-save | High | **Complete** | `load_store` recovers valid `.bak` when `config.json` is missing. |
| FIX-10 | Single-instance protection | High | **Complete** | Named Win32 mutex (`Win32_Security`, `SingleInstanceGuard`). |

---

## 2. Important Missing Functionality Backlog

| Feature | Description | Priority | Status / Target |
| --- | --- | --- | --- |
| Execution limits | Stop automatically after `N` executions. | High | **Implemented (B1)** |
| Run duration limit | Stop automatically after a configured duration (e.g. 30 min, 2 hr). | High | **Implemented (B1)** |
| Start countdown | Delay before first execution so the user can switch to the target app. | High | **Implemented (B1)** |
| Configurable first execution | Execute immediately at `t = 0` or wait for the first interval `t = I`. | High | **Implemented (B1)** |
| Mouse scrolling | Vertical and horizontal scrolling by configurable wheel amounts. | High | **Implemented (B2)** |
| Double-click / multi-click | Native double-click / configurable click count and spacing. | High | **Implemented (B3)** |
| Mouse movement | Move cursor without clicking (fixed or relative position). | High | **Implemented (B3)** |
| Text typing (Unicode) | Enter predefined text via `KEYEVENTF_UNICODE` (no clipboard; **never logged**). | High | **Implemented (B4)** |
| Multimedia keys | Volume Mute/Down/Up and Media Next/Prev/Play-Pause (`113` keys + `8` modifiers). | High | **Implemented (B5)** |
| Individual action testing | Execute a single selected action once without starting the full profile. | High | **Implemented (B6)** |
| Customizable global hotkeys | Rebind Start/Pause and Emergency Stop live via Hotkeys dialog (with rollback on failure). | High | **Implemented (C4)** |
| Action duplication | Duplicate an existing action with chain target remapping. | High | **Implemented (C1)** |
| Action reordering | Move actions up/down without breaking `Before`/`After` chains. | High | **Implemented (C1)** |
| Named actions | Optional custom display name per action (privacy-safe for `TypeText`). | High | **Implemented (C1)** |
| Undo / redo editing | Bounded undo/redo snapshot history (`50` steps) for profile edits. | High | **Implemented (C3)** |
| Profile duplication | Clone an existing profile into a new one with unique copy naming. | Medium | **Implemented (C2)** |
| Built-in profile templates | Starter templates (`Keep Active`, `Fast Left Clicker`, `Dashboard Refresh`). | Medium | **Implemented (C2)** |
| Live execution stats | Low-overhead visible stats bar (`0%` idle/tray CPU, no `SetTimer` polling). | High | **Implemented (C5)** |
| Profile renaming | UI control for existing `ProfileStore::rename_profile`. | Medium | **Complete (FIX-5)** |
| Single-instance protection | Prevent two Otto processes from colliding. | High | **Complete (FIX-10)** |

---

## 3. Expanded Action Library (Proposed)

### Keyboard
- Press key *(existing)*
- Keyboard shortcut / chord *(existing)*
- Hold key *(existing)*
- **Type text** (Unicode via `SendInput`, optional per-character delay; privacy-safe logging)
- **Explicit Key Down / Key Up** (requires strict `HeldInputs` ownership validation and guaranteed reverse-order cleanup on cancel/stop)
- **Multimedia keys** (Volume Up/Down/Mute, Play/Pause, Next Track, Previous Track)
- **Multi-key non-modifier simultaneous press**
- **Standalone modifier selection** in UI *(model already supports it)*
- **Optional scan-code input mode** (`KEYEVENTF_SCANCODE`) for apps needing physical-key semantics

### Mouse
- Click *(existing)*
- Hold button *(existing)*
- **Double-click / configurable click count** + spacing
- **Move cursor** (without clicking; configurable duration; linear or smooth easing)
- **Scroll** (vertical & horizontal wheel deltas)
- **Drag and drop** (from `(x1, y1)` to `(x2, y2)` with interruptible hold/move)
- **Combined keyboard + mouse actions** (e.g., `Shift+Click`, `Ctrl+Click`)

### Flow Control
- **Wait / delay** (interruptible via `Control::wait_until`)
- **Repeat group** (nested/bounded repetition blocks)
- **Stop automation**
- **Pause automation**

### Desktop
- **Open application**
- **Focus window**
- **Open file or folder**
- **Play notification sound**

---

## 4. Expanded Trigger System

Builds on Otto's existing dependency-validated trigger system rather than introducing a scripting language:

| Trigger | Example | Status |
| --- | --- | --- |
| On interval | Press Space every 60 seconds | **Existing** |
| Before action | Press Shift before Action 3 | **Existing** |
| After action | Click 500 ms after Action 2 | **Existing** |
| On start | Execute once when automation begins | Proposed |
| On completion | Play a sound when a sequence finishes | Proposed |
| After elapsed time | Execute after 30 minutes | Proposed |
| On hotkey | Execute a specific action or profile | Proposed |
| At specific time | Execute at 9:00 AM | Proposed (needs `Scheduled` wiring) |
| When window is active | Execute only while Notepad is focused | Proposed (`GetForegroundWindow`) |
| After user inactivity | Execute after idle period | Proposed (`GetLastInputInfo`, no hooks) |
| When window opens | Start routine when target window appears | Proposed |

---

## 5. Execution Settings & Optional Jitter

Dedicated execution settings panel/section:
- **Start countdown:** e.g. `3 seconds` before first dispatch.
- **Stop condition:** Manual only | After `N` executions | After duration | At specific time.
- **First execution:** Immediate (`t = 0`) vs. wait for first interval (`t = I`).
- **Completion notification:** Optional sound when automation completes.
- **Optional randomized timing variation (jitter):** Off by default; deterministic deadline grid remains the default. Useful for testing variable input timing.

---

## 6. Application-Aware Automation (v0.4.0)

Highest-impact post-core safety upgrade. Uses foreground-window inspection (`GetForegroundWindow`)—no global hooks or background injection:

| Feature | Benefit | Status |
| --- | --- | --- |
| Application targeting | Restrict automation to a selected executable (e.g., `notepad.exe`). | **Implemented (D1–D3)** |
| Window targeting | Restrict automation to a specific window title substring. | **Implemented (D1–D3)** |
| Window-relative coordinates | Pure `window_to_virtual` / `virtual_to_window` helpers (checked `i64` math). | **Implemented (D3)** |
| Focus-loss protection | Choose: **Skip**, **Pause**, or **Stop** (hook-free `GetForegroundWindow` check). | **Implemented (D1–D3)** |
| Window existence checks | Stop automatically if the target window closes. | Backlog |
| Application-specific profiles | Associate profiles with target apps. | Backlog |

---

## 7. Action Management & UX Improvements (v0.3.0)

- **Custom action names** (identify by purpose instead of row number).
- **Stable action IDs** (preserve `Before`/`After` references across reordering; invalidate broken references explicitly on delete instead of converting to `Interval`).
- **Drag-and-drop / Up-Down reordering**.
- **Duplicate action**.
- **Action groups / folders**.
- **Undo and redo** for profile editing.
- **Action descriptions / notes**.
- **Context menus** (Edit, Duplicate, Test, Enable/Disable, Delete).
- **Searchable key selector** (avoid scrolling through 107 keys).
- **Multi-select actions** (batch enable/disable/delete).

---

## 8. Live Execution Dashboard

Low-overhead live readout (updated only while visible, preserving ≈ 0% idle/tray CPU):
- Elapsed time
- Total actions dispatched (note: "accepted by Windows", never claimed as "processed by target")
- Skipped occurrences
- Dispatch errors
- Upcoming actions with countdown to next deadline
- Per-action execution counts, remaining repetitions, average dispatch latency, currently held inputs, and last stop reason

---

## 9. Dedicated Settings Window

| Category | Settings |
| --- | --- |
| General | Launch minimized, minimize on close, remember window position, optional launch at Windows startup (always starts **idle**, never auto-resumes) |
| Appearance | System / Light / Dark theme, compact layout |
| Hotkeys | Start, Pause, Resume, Stop, and per-profile hotkeys |
| Execution | Default interval, start countdown, completion behavior |
| Safety | Focus protection, max run duration, dispatch rate limit |
| Notifications | Start, stop, completion, and error sounds |
| Storage | Open config folder, portable-mode status, backup & restore |
| Diagnostics | Version, executable path, export diagnostics, reset settings |

---

## 10. Advanced / Future Candidates (v0.5.0+)

| Feature | Usefulness | Complexity | Scope Note |
| --- | --- | --- | --- |
| Profile-specific global hotkeys | Very high | Medium | Uses `RegisterHotKey` + conflict validation. |
| Hold-to-run hotkey | High | Medium | Verify no global hook needed; note `RegisterHotKey` only reports key-down. |
| Quick profile switching from tray | High | Low | Add submenu to `src/tray/mod.rs`. |
| Nested repeat groups | High | Medium | Extend sequence/plan model. |
| Custom weekday scheduling | High | Low | Bitmask over `Weekday` in `scheduler::schedule`. |
| Multiple daily execution times | High | Medium | List of times in `SchedulePlan`. |
| Built-in profile templates | High | Low | Starter profiles (e.g., keep-active, clicker, refresh). |
| Profile folders / categories | Medium | Low | Metadata in `Profile`. |
| Import/export entire configuration | High | Low | Reuses `serialize_store`/`parse_store`. |
| Profile history & backups | Medium | Medium | Rolling local `.bak` snapshots. |
| On-screen running indicator | Medium | Low | Small layered click-through pill/badge. |
| Keep computer awake while running | Medium | Low | `SetThreadExecutionState` (auto-cleared on stop). |
| Command-line interface (CLI) | Medium | Medium | Run/list profiles headless or launch into profile. |
| Windows UI Automation targeting | High | High | Separate major dependency/complexity evaluation. |
| Pixel-color conditions | Medium | Medium | Deliberate scope expansion; defer past v0.4. |
| Local macro recording | High | High | Requires separate approval if global hooks are used; defer past v0.4. |
| Optional controller support | Low | High | Low priority; defer indefinitely. |

---

## 11. Recommended Expanded Roadmap

```text
v0.1.0 — Complete & harden existing product (Phase 7 + FIX-1..FIX-11)
  • Wire Sequence & Scheduled modes end-to-end
  • Subscribe to WTSRegisterSessionNotification (session-lock protection)
  • Expose Recover button, Rename profile, and left/right/standalone modifiers
  • Fix remove_action dependency handling & upstream coordinate bounds check
  • Add single-instance mutex & crash-recovery .bak check
  • Complete Phase 7 security review, >= 8 h soak, benchmarks, cargo audit, release

v0.2.0 — Expanded automation (COMPLETE — local, awaiting push/publish approval)
  • Execution count & duration limits, start countdown, immediate-first option
  • Mouse scrolling (V/H), double/multi-click, move-without-click, drag-and-drop
  • Unicode text typing (no clipboard, never logged) & multimedia keys
  • Explicit key-down/key-up (with strict ownership/cleanup)
  • Additional triggers (On start, On completion, After elapsed time)
  • Individual action testing
  • Contextual Mode Settings UI (Interval / Sequence / Schedule + delay labels)
  • Segoe UI Variable Text & Cascadia Mono typography + dual-DIB theme cross-fade

v0.3.0 — Usability & configuration (COMPLETE — local, awaiting push/publish approval)
  • Named actions & stable action IDs (ActionId + legacy JSON migration)
  • Action duplication, reordering, undo/redo, custom context menus, searchable key picker
  • Dedicated Settings window (Theme, Minimize-to-tray, Hotkeys, Storage, About) & persisted AppSettings
  • Live execution dashboard (low-overhead, visible-only updates)
  • Profile duplication & starter templates

v0.4.0 — Application-aware automation (COMPLETE — local, awaiting push/publish approval)
  • Foreground process / window targeting (GetForegroundWindow)
  • Window-relative coordinates
  • Focus-loss protection (pause / skip / stop) & window-close stop (EnumWindows)
  • Profile-specific hotkeys (RegisterHotKey + conflict checks) & persisted app-specific profiles

v0.5.0 — Power features & polish (COMPLETE — local, awaiting push/publish approval)
  • Quick profile switching from system tray submenu (Idle-only)
  • Custom weekday scheduling (bitmask) & multiple daily execution times
  • Keep computer awake while running (SetThreadExecutionState RAII guard)
  • On-screen floating running indicator pill (click-through, opt-in)
  • Full config import/export, open config folder, & 3-copy rolling .bak backups

Deferred past v0.5.0 (evaluate separately):
  • Windows UI Automation targeting, local macro recording, CLI, hold-to-run hotkey, controller support
```

---

## 12. Top 15 Recommended Additions (Summary)

1. Complete `Sequence` and `Scheduled` modes *(Essential)*
2. Mouse scrolling *(Essential)*
3. Double-click and multi-click *(Essential)*
4. Execution count and duration limits *(Essential)*
5. Start countdown *(Essential)*
6. Customizable global hotkeys *(Essential)*
7. Individual action testing *(High)*
8. Named actions and stable IDs *(High)*
9. Action duplication and reordering *(High)*
10. Application focus protection *(High)*
11. Text typing (Unicode, privacy-safe) *(High)*
12. Mouse movement and dragging *(High)*
13. Live execution statistics dashboard *(High)*
14. Window-relative coordinates *(Medium)*
15. Profile-specific hotkeys *(Medium)*

---

## 13. Deliberate Non-Goals

To keep Otto simple, small, and trustworthy, these remain explicitly excluded:
- AI integration / agents
- Cloud synchronization or user accounts
- Plugin marketplaces
- Embedded browsers / DOM automation
- Arbitrary scripting language
- Remote control
- Kernel-level drivers or input injection
- Complex visual node-based programming editors
- Telemetry or paid services
