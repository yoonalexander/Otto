# Otto — Complete Features & Functionality Reference

**Version:** `0.1.0` (MIT License)  
**Platform:** Windows 10 22H2 and Windows 11 (x64)  
**Stack:** Rust (2024 edition) + `windows` crate `0.62.2` only (native Win32 UI, zero external GUI/async/network/serde crates)  
**Architecture:** Offline, single portable executable (`Otto.exe`), no administrator privileges required, no telemetry, no accounts, no global keyboard/mouse hooks.

> **Status note:** This document catalogs every implemented feature and functionality directly from the codebase, clearly distinguishing between:
> - **Live in app (UI + Engine):** Wired end-to-end into `Otto.exe`.
> - **Core/library implemented (not yet wired into UI):** Implemented and unit-tested in `src/`, ready for UI wiring.
> - **Planned / Out of scope:** Explicitly scheduled for Phase 7 or excluded by design.

---

## 1. Keyboard Automation (`src/input/key.rs`, `src/input/keyboard.rs`, `src/input/win/`)

### 1.1 Supported Keys — 115 Distinct Logical Identities
All keys are strongly typed Rust enums (`Key` and `Modifier`), never arbitrary strings or raw virtual-key codes.

- **107 Non-Modifier Keys (`Key::ALL`):**
  - **Letters (26):** `A`–`Z`
  - **Top-Row Digits (10):** `0`–`9`
  - **Function Keys (24):** `F1`–`F24`
  - **Navigation & Editing (15):** `Up Arrow`, `Down Arrow`, `Left Arrow`, `Right Arrow`, `Home`, `End`, `Page Up`, `Page Down`, `Insert`, `Delete`, `Backspace`, `Enter`, `Tab`, `Escape`, `Space`
  - **System & Lock Keys (5):** `Print Screen`, `Scroll Lock`, `Pause/Break`, `Caps Lock`, `Num Lock`
  - **Numpad (16):** `Numpad 0`–`Numpad 9`, `Numpad +`, `Numpad -`, `Numpad *`, `Numpad /`, `Numpad .`, `Numpad Enter`
  - **Punctuation / OEM Keys (11, US-layout named):** `Semicolon`, `Equals`, `Comma`, `Minus`, `Period`, `Slash`, `Backquote`, `Left Bracket`, `Backslash`, `Right Bracket`, `Quote`
- **8 Left/Right Modifiers (`Modifier::ALL`):**
  - `Left Ctrl`, `Right Ctrl`
  - `Left Shift`, `Right Shift`
  - `Left Alt`, `Right Alt`
  - `Left Win`, `Right Win`

### 1.2 Key Chords & Validation
- **Primary key + modifiers (`KeyChord::Combo`):** Zero or more modifiers combined with exactly one primary key.
- **Standalone modifier presses (`KeyChord::Standalone`):** Pressing a single left or right modifier by itself (distinct from an incomplete chord; chords without a primary key are unrepresentable).
- **Canonical ordering:** Modifiers are always ordered `Ctrl`, `Shift`, `Alt`, `Win` (left before right).
- **Display labels:** Left modifiers drop the side inside a chord (`Ctrl+S`), while right modifiers keep it (`Right Ctrl+S`) and standalone presses show the full label (`Left Shift`).
- **Validation rules (`KeyValidationError`):**
  - Rejects duplicate modifiers.
  - Rejects conflicting left+right sides of the same modifier (e.g., `Left Ctrl` + `Right Ctrl`).
  - Rejects hold times that are negative, `NaN`, infinite, unrepresentable, or exceed `MAX_HOLD`.

### 1.3 Hold Durations
- **Zero hold (`Duration::ZERO`):** Ordinary press-and-release.
- **Non-zero hold:** Presses and keeps the chord held for the configured duration (fractional seconds accepted), up to **`MAX_HOLD` = 1 hour (3,600 seconds)** as a typo/safety bound.
- All holds are **interruptible** via `Control::wait_until` (never `thread::sleep`).

### 1.4 Deterministic Event Expansion & Win32 Dispatch
- **Press order:** Modifiers pressed in canonical order, primary key last.
- **Release order:** Primary key released first, modifiers released in exact reverse order.
- **Win32 `SendInput` backend (`WinKeyboardSink`):**
  - Exhaustive, wildcard-free mapping of all 115 `KeyboardInput` identities to Win32 `VIRTUAL_KEY` codes and `KEYEVENTF_EXTENDEDKEY` flags.
  - Preserves left vs. right modifiers (`VK_L*`/`VK_R*`, with `Right Shift` non-extended).
  - Preserves numpad vs. top-row distinctions (e.g., `Numpad Enter` = `VK_RETURN` + extended flag vs. `Enter` = `VK_RETURN` non-extended; `Numpad /` = `VK_DIVIDE` + extended).
  - **Zero internal retries** to avoid double-firing or masking OS errors.
  - Exact return-count translation: `sent == len` → `Ok(())`, `sent == 0` → `DispatchError::Failed` (with `GetLastError`), `0 < sent < len` → `DispatchError::Partial { accepted }`, impossible `sent > len` → fail-closed `Partial`.
  - Testable via private `RawSendInput` seam without sending real input.

---

## 2. Mouse Automation (`src/input/mouse.rs`, `src/input/win/mouse.rs`, `src/input/win/mouse_math.rs`)

### 2.1 Supported Buttons — 5 Buttons (`MouseButton::ALL`)
- `Left`
- `Right`
- `Middle`
- `Mouse 4` (`X1` / `XBUTTON1`)
- `Mouse 5` (`X2` / `XBUTTON2`)
- Case-insensitive label/alias parsing (`left`, `right`, `middle`, `mouse 4`, `mouse4`, `x1`, `xbutton1`, `button 4`, `mouse 5`, `mouse5`, `x2`, `xbutton2`, `button 5`).

### 2.2 Position Modes (`MousePosition` / `MousePosMode`)
- **Current position (`Current`):** Clicks wherever the cursor currently is without moving it. Queries no screen metrics.
- **Fixed virtual-desktop coordinates (`Fixed { x, y }`):** Moves to exact physical virtual-desktop pixel `(x, y)` before clicking. Full support for **negative coordinates** (monitors positioned left of or above the primary display).
- **Relative offset (`Relative { dx, dy }`):** Moves the cursor by signed pixel offsets `(dx, dy)` relative to its current position before clicking.

### 2.3 Cursor Restoration Policy
- Available for **Fixed** position clicks (`restore_cursor` checkbox with built-in `?` help button).
- Uses `should_restore_cursor(expected_target, current_pos, tolerance_px)` to restore the cursor **only** if it remained within `tolerance_px` per axis of the target during the click/hold—preventing Otto from fighting manual user pointer movement.

### 2.4 Hold Durations & Win32 Dispatch
- Supports zero-hold clicks and held button presses up to **`MAX_HOLD` = 1 hour**, interruptible mid-hold.
- Normalizes virtual-desktop coordinates `(x, y)` to Win32 `[0..=65535]` for `MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` using overflow-safe `i64` arithmetic, clamping out-of-range coordinates and rejecting non-positive desktop dimensions.
- Lazily queries virtual-desktop bounds only when a batch contains `MoveTo`.
- Uses `SendInput` (`MOUSEINPUT`) with zero internal retries and a private `RawMouseSendInput` test seam.

---

## 3. Input Ownership, Held-Input Tracking & Fail-Safe Cleanup (`src/input/held.rs`, `src/input/mouse.rs`)

- **Exclusive engine-thread ownership:** Only the engine thread owns `HeldInputs`, `HeldMouseButtons`, `WinKeyboardSink`, and `WinMouseSink`. No other thread ever dispatches input, including during shutdown or timeout.
- **Conservative ownership:** Rejects duplicate key-down/button-down requests and unmatched key-up/button-up requests *before* calling the sink.
- **Partial dispatch accuracy:** Updates tracked held state strictly from the OS-confirmed accepted prefix.
- **Fail-closed on invalid sink responses:** If a sink violates the contract by reporting `Partial { accepted: 0 }` or `accepted >= batch.len()`, Otto refuses to panic, retains targeted releases as held, records targeted presses as potentially held, and returns `InvalidSinkResponse`.
- **Best-effort reverse-order cleanup (`release_all`):**
  - Releases only tracked inputs/buttons in reverse acquisition order (one release event per tracked entry).
  - Continues best-effort past individual release failures.
  - Only confirmed releases are removed; unresolved entries stay tracked and return `Err(CleanupError)` so cleanup can never falsely report success.
  - Retrying `release_all` (via `Recover`) attempts only the remaining unresolved entries.

---

## 4. Action Chaining & Triggers (`src/automation/engine.rs`, `src/app/mod.rs`)

Each action in a profile can be configured with one of three execution triggers (`ActionTrigger`):
- **On interval (`Interval`):** Fires independently on its own repeating deadline grid (`Hours`, `Minutes`, `Seconds`, `Milliseconds`; strictly > 0 ms).
- **Before # (`Before { target_index, delay }`):** Fires immediately *before* another action (1-based target index in the UI), with an optional delay in milliseconds.
- **After # (`After { target_index, delay }`):** Fires immediately *after* another action (1-based target index in the UI), with an optional delay in milliseconds.

### Chaining Safety & Validation
- Rejects out-of-bounds target references.
- Rejects self-referencing triggers (`Before`/`After` itself).
- Rejects dependency cycles (graph-coloring cycle detection).
- Rejects plans that enable a chained action whose target action is disabled.
- Requires at least one enabled `On interval` root action to drive chained actions.
- **Automatic cleanup on delete:** When an action is removed, any triggers pointing after it shift down by 1; any trigger pointing directly at the deleted action resets to `On interval` (1 s default if zero) with a logged warning so it never silently targets a different row.

---

## 5. Scheduling & Timing Modes (`src/scheduler/`)

### 5.1 Monotonic Clock (`scheduler::clock`)
- `Clock` trait with `MonotonicClock` (production `Instant::now`) and `FakeClock` (deterministic overflow-safe test double).

### 5.2 Interval Mode (`scheduler::interval`) — **Live in App**
- **Drift-free deadline grid:** Deadlines strictly follow $D_n = T_0 + n \cdot I$ (`u128` nanosecond math, overflow-safe). Zero drift verified across simulated 24 hours (86,400 ticks).
- **Deterministic tie ordering:** Simultaneous due events are sorted by `(deadline, action_index)`.
- **Missed-tick skipping:** If ticks are missed (sleep, CPU spike, long hold), emits at most **one** event per action aligned to the latest due grid tick and reports `skipped_ticks`—never bursts missed executions.
- **Overflow-safe deactivation:** Entries exceeding `Instant`/`u64` limits deactivate cleanly without panicking.

### 5.3 Sequence Mode (`scheduler::sequence`) — **Core/Library Implemented**
- `SequencePlan` + zero-sleep deterministic `SequenceRunner` state machine (designed to plug into `Control::wait_until`).
- Repeat policies (`SequenceRepeat`): `Once`, `Count(n)` (`n >= 1`), `Infinite` (saturating cycle counter).
- Per-step `delay_before` (interruptible, zero allowed) and `hold` (bounded by `MAX_HOLD`).
- Supports `reset()`, `completed_cycles()`, `is_finished()`.
- Validation errors: `EmptySequence`, `InvalidRepeatCount`, `HoldTooLong`.

### 5.4 Scheduled Mode (`scheduler::schedule`) — **Core/Library Implemented**
- Dependency-free proleptic Gregorian `LocalDateTime` (Howard Hinnant `days_from_civil` / `civil_from_days`, leap-year validation, `add_days`, `to_epoch_secs_naive`, `Weekday`).
- Recurrence rules (`ScheduleRecurrence`): `Once { at }`, `Daily { hour, minute, second }`, `Weekdays { hour, minute, second }` (Mon–Fri).
- `next_run_after` and `evaluate_tick` with configurable grace window (`due_now`, `next_run`, `skipped_missed`).
- Safe against forward sleep jumps (no backlog bursts) and backward DST/NTP clock jumps.

---

## 6. Lifecycle Control, Cancellation & Bounded Shutdown (`src/automation/control.rs`, `src/automation/engine.rs`)

### 6.1 Lifecycle Phases (`Phase`)
- `Idle` → `Running` ⇄ `Paused` → `Stopping` → `Idle`
- `Faulted`: Unresolved held-input cleanup failure or engine panic. Blocks restarting until explicit `Recover` succeeds.

### 6.2 Synchronization & Generation Fencing
- **Single source of truth:** `ControlState { run_gen, cancelled_gen, paused, shutdown, acked_gen, phase }` behind one `Mutex` + `Condvar` (no separate atomic generation field).
- **Strict lock order:** Always `dispatch_gate` → `state`.
- **No lost or spurious wakeups:** `wait_until` checks `classify` under lock before sleeping, uses `wait_timeout_while`, and recomputes remaining duration from the monotonic clock after every wakeup.
- **Fixed interrupt priority:** `Shutdown` > `Cancelled` > `Superseded` > `Paused` > `Deadline`.
- **Generation fencing:**
  - `begin_run` succeeds *only* in `Phase::Idle` and allocates `run_gen + 1`.
  - Pause/resume commands carry their target `run_gen` and reject stale, cancelled, or wrong-phase requests.
  - Queued actions carry their generation; stale actions are dropped.
- **Pause policy:** Pausing releases all currently held keyboard and mouse inputs.
- **No `thread::sleep` in engine:** Every interval, delay, and hold wait uses `Control::wait_until`.

### 6.3 Three-Stage Cancellation Contract
1. **Request (`request_cancel`):** Callable from any thread (UI or hotkey forwarder). O(1), non-blocking, idempotent (`max(cancelled_gen, run_gen)`), bypasses the command queue, never acquires `dispatch_gate`.
2. **Acknowledgment (`acknowledge_cancel`):** Engine observes cancel (or dispatch gate refuses), records `acked_gen = run_gen`, emits `EngineEvent::Acknowledged`. Guarantee: no automation dispatch begins for that generation or older after acknowledgment.
3. **Cleanup & Final State:** Engine releases all held inputs (exempt from cancel refusal), then publishes `Idle` (or `Faulted` if any release failed). UI shows `[STOPPING] Releasing inputs...` in between and only reports `Idle` after cleanup finishes.

### 6.4 Panic Guard & Bounded Shutdown
- **Panic guard:** Engine loop runs inside `catch_unwind`. On a recoverable panic, the engine thread performs best-effort `release_all`, sets `Phase::Faulted`, emits `Faulted` + `ShutdownComplete { clean: false }`.
- **Bounded shutdown (`shutdown(timeout)`):**
  - Default UI timeout: **2 seconds**.
  - Sets `shutdown = true` + `request_cancel`, waits via `recv_timeout(2s)` for `ShutdownComplete`.
  - Joins the engine thread *only* after `ShutdownComplete` arrives.
  - On timeout, returns `ShutdownResult::ForcedExitTimeout` without an unbounded `join()` and without dispatching cleanup from another thread.

---

## 7. Multi-Monitor, DPI & Display Safety (`src/display/`)

### 7.1 Monitor Enumeration (`display::model`, `display::win`)
- Pure `DisplayProvider` trait + `MockDisplayProvider` + Win32 `WinDisplayProvider` (`EnumDisplayMonitors`, `GetMonitorInfoW`, `GetDpiForMonitor` with 96 DPI fallback).
- Captures stable `MonitorId`, physical `bounds`, `work_area`, `is_primary`, `dpi_x`, `dpi_y`.
- Deterministic monitor sorting (`sort_monitors`).

### 7.2 Coordinate Conversion & Revalidation (`display::coords`)
- Stores saved targets as `MonitorTarget { monitor_id, rel_x, rel_y }` (physical pixel offsets relative to the monitor's top-left corner).
- Strict `MonitorId` lookup (`virtual_to_target` / `target_to_virtual`): **never** silently redirects to another monitor or the primary display.
- Supports negative monitor coordinates and mixed-DPI scaling (`logical_to_physical` / `physical_to_logical`, 96 DPI base).
- `revalidate_targets` checks all saved targets against active topology and returns per-target errors (`MonitorNotFound`, `OutOfBounds`, `PointNotOnAnyMonitor`).

### 7.3 Visual Position Picker Overlay (`display::picker`, `src/ui/win.rs`)
- Triggered by the `Pick Pos` button in the mouse action editor.
- Opens a semi-transparent (`alpha = 110`) topmost layered popup (`WS_EX_TOPMOST | WS_EX_LAYERED`, `IDC_CROSS` crosshair cursor) spanning the entire virtual desktop.
- **Click** confirms `(x, y)` without passing the click through to underlying windows; **Esc** or **right-click** cancels.
- Zero global mouse hooks.
- Stores both raw virtual-desktop coordinates and monitor-relative `MonitorTarget` (`last_picked_target`).

### 7.4 Display Topology Change Handling (`display::topology`, `src/app/mod.rs`)
- Handles Win32 `WM_DISPLAYCHANGE`.
- `TopologyGuard::validate_targets` returns `Valid`, `Invalid { invalid_targets }`, or `QueryFailed { detail }`.
- On invalid target or query failure, logs a plain-language warning and **immediately stops** active automation (`Running`/`Paused`). Never redirects targets.

---

## 8. Global Hotkeys & Recursion Prevention (`src/hotkeys/`)

### 8.1 Win32 `RegisterHotKey` Backend (`hotkeys::backend`, `hotkeys::win`)
- Runs on a dedicated message thread with `MOD_NOREPEAT` (no global keyboard/mouse hooks).
- Clean queue initialization (`PeekMessageW`) and shutdown (`PostThreadMessageW(WM_QUIT)`).
- Atomic rollback on partial registration failure (via `RawHotkeyRegistrar` seam).
- Clear Win32 error `1409` ("already used by another program") reporting.

### 8.2 Default Bindings & Behavior
- **`F8` (`ControlHotkeyRole::Toggle`):** Transitions `Idle → Running → Paused → Running`; ignored during `Stopping` or `Faulted`.
- **`F9` (`ControlHotkeyRole::EmergencyStop`):** **Always** honored immediately—even from `Paused` or during dispatch. Forwarder thread calls non-blocking `control.request_cancel` directly before posting `WM_HOTKEY_EVENT` (`WM_APP + 2`) to the UI thread.
- **Start safety lock:** If `EmergencyStop` fails to register at startup, `Start` is blocked and the exact registration error is logged.

### 8.3 Conflict Validation & Runtime Guard (`hotkeys::conflict`)
- **Uniqueness check:** Rejects duplicate control hotkey bindings (side-independent `Ctrl`/`Alt`/`Shift`/`Win`).
- **Conservative static cross-action check (before every `Start`):**
  - Evaluates each keyboard action's *effective chord* (its own modifiers plus modifiers held by any other nonzero-hold action).
  - Bare-key control hotkeys (e.g., `F8`/`F9`) conflict with any action sending that key regardless of modifiers.
  - Modified control hotkeys (e.g., `Ctrl+Shift+F9`) conflict if the key matches and the effective modifier set is a superset.
- **Fail-safe runtime guard (`RuntimeHotkeyGuard`):** Checks dispatches against registered control hotkeys and refuses ambiguous/conflicting chords. Never delays, filters, or suppresses incoming Emergency Stop events.

---

## 9. Profiles & Resilient Configuration Storage (`src/profiles/`)

### 9.1 Profile Store & CRUD (`profiles::mod`)
- Schema-versioned store (`CURRENT_SCHEMA_VERSION = 1`).
- Stores only user-configured data (`ProfileId`, `name`, `actions: Vec<EditableAction>`), never runtime or held-input state.
- Stable deterministic IDs (`default`, `profile-2`, `profile-3`, ...).
- CRUD operations (all **Idle-only** in UI/controller):
  - Create profile (with default actions, rejects empty or case-insensitive duplicate names).
  - Select/switch profile.
  - Rename profile (in library).
  - Delete profile (refuses deleting the last remaining profile; falls back cleanly to first remaining profile if active).
- Autosaves to disk after Idle edits when writable.

### 9.2 Storage Location & Portable Mode (`profiles::storage`)
- **Default mode:** `%LOCALAPPDATA%\Otto\config.json`.
- **Portable mode:** Activated **only** when a file named `portable.flag` exists next to `Otto.exe`; stores `config.json` in the executable's directory.
- **No silent fallback:** Otto never switches storage locations based on folder permissions.
- **Unwritable folder behavior:** Logs a persistent warning naming the directory and mode (and suggesting moving Otto or removing `portable.flag` in portable mode), switches to read-only/in-memory mode, disables autosave, and keeps Export usable.

### 9.3 Strict JSON Codec, Atomic Writes & Recovery
- **Zero-dependency strict JSON codec** (`serialize_store`/`parse_store`).
- **Nesting-depth hardening:** Enforces `MAX_JSON_DEPTH = 32` to guard against stack overflow on untrusted/malformed input.
- **Atomic writes (`save_atomic`):** Writes `config.json.tmp`, calls `sync_all()`, safely swaps existing `config.json` to `config.json.bak` before renaming (handling Windows `rename` semantics).
- **Resilient load (`load_store`):**
  - Missing file → loads default store.
  - Newer unsupported `schema_version` → opens **read-only** without overwriting the file and logs an error.
  - Corrupt/invalid file → backs up to `config.json.bad-<unix_secs>`, loads defaults, and warns the user.

### 9.4 Profile Import & Export
- One-click **Export** and **Import** buttons in the UI (defaults to `exported-<profile-id>.json` in the config dir or temp dir).
- Imports are treated as untrusted data: validated identically to internal profiles, disambiguate duplicate names (`Name (imported)`, `Name (imported 2)`, ...), and **never** auto-start automation.

---

## 10. System Tray & Power/Session Handling (`src/tray/mod.rs`, `src/app/mod.rs`, `src/ui/win.rs`)

### 10.1 System Tray Icon & Menu (`Shell_NotifyIconW`)
- RAII `TrayIcon` handle removes the icon cleanly (`NIM_DELETE`) on `Drop`.
- Closing the main window (`WM_CLOSE`) hides Otto to the tray instead of terminating active automation.
- Dynamic phase-aware tooltip (`NIM_MODIFY`/`NIF_TIP`), updated only when the phase changes:
  - `Otto — Ready`
  - `Otto — Running`
  - `Otto — Paused`
  - `Otto — Stopping...`
  - `Otto — Fault`
- Phase-aware context menu:
  - `Open Otto`
  - `Start` (displays as `Resume` when `Paused`; grayed when `Running`/`Stopping`/`Faulted`)
  - `Pause` (enabled only when `Running`)
  - `Stop` (enabled when `Running`/`Paused`/`Stopping`)
  - `Exit Otto` (initiates bounded 2 s shutdown and cleanup)

### 10.2 Power & Session Event Handling
- Handles `WM_POWERBROADCAST` (`PBT_APMSUSPEND`, `PBT_APMRESUMEAUTOMATIC`, `PBT_APMRESUMESUSPEND`) and `WM_WTSSESSION_CHANGE` (`WTS_SESSION_LOCK`, `WTS_SESSION_UNLOCK`).
  - *Note:* `WTSRegisterSessionNotification` subscription is deferred (avoids adding `Win32_System_RemoteDesktop`).
- `Suspend` and `SessionLock` safely stop active automation (`Running`/`Paused`) so no keys remain held across sleep or lock screens.
- `Resume` and `SessionUnlock` **never** auto-restart automation or replay missed ticks.

---

## 11. Graphical User Interface (`src/ui/win.rs`, `src/ui/model.rs`, `src/ui/capture.rs`)

Native Win32 window built solely with `windows = "0.62.2"`. Zero `static mut` (uses `GWLP_USERDATA`), strictly message-driven (`GetMessageW`, zero `SetTimer` polling, zero continuous repaint).

### 11.1 Main Window Controls
- **Profile bar:** Live profile dropdown (`CBN_SELCHANGE`), `New Prof`, `Del Prof`, `Export`, `Import`, `Theme` toggle.
- **Mode dropdown:** Displays `Interval`, `Sequence`, `Schedule` (live execution uses `Interval` mode with `Before`/`After` chaining).
- **Action list:** Listbox showing all actions with explicit `[ON]`/`[OFF]` text indicators (never color alone), human-readable target summary, trigger timing, and hold time. Clicking a row loads it into the editor.
- **Action editor:**
  - **Type selector:** `Keyboard` or `Mouse`.
  - **Keyboard controls:** Key dropdown (all 107 `Key::ALL`), `Ctrl`/`Shift`/`Alt`/`Win` modifier checkboxes, **`Capture`** button.
  - **Mouse controls:** Button dropdown (all 5 `MouseButton::ALL`), Position mode dropdown (`Current`, `Fixed`, `Relative`), `X`/`Y` edits + `Restore cursor` checkbox + `?` help button (shown in `Fixed` mode), `dX`/`dY` pixel offset edits (shown in `Relative` mode), **`Capture`** button (mouse button capture), **`Pick Pos`** button (visual screen position picker).
  - **When / Trigger controls:** `On interval`, `Before #`, `After #`, 1-based target action `#` input, optional delay (`ms`) input.
  - **Interval controls:** Separate integer inputs for `h` (hours), `m` (minutes), `s` (seconds), `ms` (milliseconds).
  - **Hold control:** Fractional seconds input (`0` = normal press/click; max `3600` s).
  - **Action CRUD buttons:** `Add`, `Update`, `Remove`, `On/Off` (toggle enabled). All edits are guarded to `Idle` phase only.
- **Execution controls:** `Start`, `Pause`, `Stop` buttons.
- **Status bar:** Accessible plain-language status with bracketed state indicator (never relies on color alone):
  - `Status: [IDLE] Ready`
  - `Status: [RUNNING] Active`
  - `Status: [PAUSED] Waiting`
  - `Status: [STOPPING] Releasing inputs...`
  - `Status: [FAULT] Check log / recover`
- **Collapsible Activity Log:** `Show/Hide Log` toggle button controlling a read-only, vertically scrollable multiline log view.

### 11.2 Capture Popups (Zero Global Hooks)
- **Keyboard Capture (`open_capture_window`):** Focused owned popup window handling `WM_KEYDOWN`/`WM_SYSKEYDOWN`. Bare `Esc` cancels; modifier-only presses wait for primary key; supports extended `VK_RETURN` → `Numpad Enter`.
- **Mouse Button Capture (`open_mouse_capture_window`):** Focused owned popup window capturing `Left`, `Right`, `Middle`, `Mouse 4` (`X1`), and `Mouse 5` (`X2`). `Esc` or closing the popup cancels cleanly.

### 11.3 Light & Dark Theme Toggle
- Live `Theme` button switching between `ThemeMode::Light` and `ThemeMode::Dark` palettes via `WM_ERASEBKGND` and `WM_CTLCOLOR*` (`EDIT`, `LISTBOX`, `STATIC`):
  - **Light:** bg `#F0F0F0`, fg `#181818`, control bg `#FFFFFF`, accent `#0078D4` (BGR `0x00D47800`).
  - **Dark:** bg `#242424`, fg `#F0F0F0`, control bg `#333333`, accent `#50B0FF` (BGR `0x00FFB050`).

### 11.4 Executable Packaging (`build.rs`, `assets/`)
- Embeds application icon (`assets/otto-app-icon.ico` via `assets/otto.rc` and `rc.exe`).
- Release builds use `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (no console window).
- Release profile: `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "unwind"`.

---

## 12. Activity Logging (`src/logging/mod.rs`)

- **Bounded FIFO ring buffer (`ActivityLog`):** Default capacity `DEFAULT_MAX_LOG_ENTRIES = 200` (minimum 1). Oldest entries evict automatically.
- **Severity levels (`LogLevel`):** `[INFO]`, `[WARN]`, `[ERROR]`.
- **Memory-only:** Never writes log files to disk by default.
- **Privacy-safe:** Never logs typed text or sensitive data beyond configured key names and action summaries.
- Formats CRLF-separated lines for the native Win32 `EDIT` control.

---

## 13. Safety, Privacy & Security Guarantees

- **Zero external runtime dependencies:** Only `windows = "0.62.2"` with 8 minimal Win32 feature groups.
- **Zero network / telemetry / accounts / cloud.**
- **Zero global keyboard or mouse hooks** (`RegisterHotKey` + focused popups + layered overlay only).
- **Isolated `unsafe`:** All pure engine/scheduler/model/profile/logging/conflict/coordinate modules carry `#![forbid(unsafe_code)]`. `unsafe` is strictly confined to `src/input/win/`, `src/display/win.rs`, `src/hotkeys/win.rs`, `src/tray/mod.rs`, and `src/ui/win.rs`, with `// SAFETY:` comments on every block.
- **Panic unwinding retained (`panic = "unwind"`)** so the engine's `catch_unwind` guard can perform best-effort cleanup.
- **Test safety:** `cargo test` and `cargo test --all-features` are 100% hermetic (mock sinks/clocks/providers). All real-input tests in `tests/windows_integration.rs` require *both* `--features windows-integration` and `--ignored`.

---

## 14. Known Limitations & Explicit Non-Goals

### Known Limitations (by OS design)
- Windows UIPI blocks synthetic input into elevated windows (unless Otto is also elevated) and into the lock screen / UAC secure desktop. Otto does not attempt to bypass these.
- A successful `SendInput` call proves Windows accepted the events, not that the target application processed them.
- Physical modifiers held by the user can combine with synthetic keys in ways static checks cannot fully predict.
- If Otto is forcibly terminated (`TerminateProcess` / Task Manager) or the engine thread becomes permanently unresponsive past the 2 s shutdown timeout, held keys/buttons cannot be released by Otto.
- OEM punctuation keys map to US-layout `VK_OEM_*` codes (`wScan = 0`); output characters depend on the active Windows keyboard layout.
- `WTSRegisterSessionNotification` subscription is not yet active (deferred to avoid adding `Win32_System_RemoteDesktop`).
- Release executables are unsigned (no paid code-signing certificate); SmartScreen may warn.

### Explicit Non-Goals
- No arbitrary scripting language, browser DOM automation, image recognition, OCR, AI agents, plugins, cloud sync, remote control, kernel-level drivers/injection, or automatic macro/workflow recording.

### Planned for Phase 7 (Release Prep)
- Security review, ≥ 8 h soak test, full Windows 10/11 multi-monitor/mixed-DPI integration matrix, `cargo audit`, per-monitor-v2 DPI manifest, version metadata, final benchmarks (`docs/BENCHMARKS.md`), and portable release packaging.
