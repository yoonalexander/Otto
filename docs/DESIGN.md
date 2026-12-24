# Otto: Technical Design Document

- **Project:** Otto
- **Product:** Lightweight Windows keyboard and mouse automation utility
- **Version:** Design specification 1.0
- **License:** MIT
- **Platform:** Windows 10 22H2 and Windows 11 (x64)
- **Language:** Rust
- **Repository:** [yoonalexander/Otto](https://github.com/yoonalexander/Otto)
- **Development status:** Phase 1, native input engine

This document defines the intended complete product, its architecture, functionality, user experience, technical requirements, safety contracts, testing strategy, and release criteria. It consolidates existing architectural decisions into the master product specification. Features described here are intended functionality, not claims that they have already been implemented.

Focused engineering references remain in:
- [ARCHITECTURE.md](ARCHITECTURE.md)
- [REQUIREMENTS.md](REQUIREMENTS.md)
- [TESTING.md](TESTING.md)
- [../ROADMAP.md](../ROADMAP.md)

---

## 1. Executive summary

Otto is a lightweight, native Windows desktop application that allows users to automate repetitive keyboard and mouse interactions without writing scripts. Users can configure individual key presses, keyboard shortcuts, held keys, mouse clicks, and timed sequences through a simple graphical interface. Automation can run at regular intervals, follow predefined sequences, or execute according to a schedule.

Otto is intended to be distributed as a standalone `Otto.exe` executable that works without additional installations, accounts, subscriptions, or internet connectivity. It should feel like a small Windows utility that users can launch, configure within seconds, and leave running unobtrusively in their system tray.

### 1.1 Product principles

| Principle | Meaning |
| --- | --- |
| Lightweight | Minimal CPU, memory, disk, and startup overhead. |
| Simple | Common automation tasks require only a few interactions. |
| Reliable | Predictable execution, timing, and lifecycle behavior. |
| Safe | Automation can always be stopped under normal operating conditions. |
| Local | No internet connection, cloud infrastructure, or external services. |
| Portable | A standalone executable with an optional portable configuration mode. |
| Free | No subscriptions, advertisements, or paid dependencies. |
| Transparent | Users can understand what Otto is doing and why an action failed. |

## 2. Product vision

Otto occupies the space between a basic auto-clicker and a comprehensive automation framework such as AutoHotkey—providing the most useful capabilities of both through a single intuitive GUI without scripting syntax.

### 2.1 Product positioning

| Capability | Basic auto-clicker | Otto | AutoHotkey |
| --- | --- | --- | --- |
| Automatic mouse clicks | Yes | Yes | Yes |
| Automatic keyboard presses | Varies | Yes | Yes |
| Keyboard combinations | Limited | Yes | Yes |
| Multiple independent actions | Limited | Yes | Yes |
| Timed sequences | Limited | Yes | Yes |
| Scheduled execution | Limited | Yes | Yes |
| Graphical configuration | Usually | Yes | Limited |
| Programming required | No | No | Usually |
| Arbitrary scripting | No | No | Yes |
| Conditional automation | Limited | Not initially | Yes |
| Lightweight execution | Usually | Design priority | Yes |

### 2.2 Target users

Otto is intended for software developers, testers, office workers, accessibility-oriented users, and general Windows power users. Otto will not attempt to bypass application restrictions, anti-cheat systems, secure desktops, or Windows security boundaries.

## 3. Product scope

### 3.1 Core functionality

- Individual keyboard presses and keyboard combinations
- Keyboard and mouse-button holds
- Mouse clicks at the current cursor position
- Mouse clicks at predefined screen coordinates
- Multiple independent repeating actions
- Ordered keyboard and mouse sequences
- One-time and recurring scheduled automation
- Multiple monitors and mixed DPI scaling
- Configurable global control hotkeys
- Emergency stopping and input cleanup
- Saved automation profiles, import, and export
- System tray operation
- Execution history and error reporting
- Light and dark appearance
- Standalone and portable execution

### 3.2 Non-goals

The initial release deliberately excludes arbitrary scripting, browser DOM automation, image recognition, OCR, AI agents, application-specific plugins, cloud synchronization, remote device control, kernel-level input injection, and automatic workflow recording.

## 4. User interface design

Otto should have a compact, desktop-native interface with minimal navigation. A user should be able to configure and start a basic automation within approximately 15 seconds without reading documentation.

### 4.1 Main window

The main window contains a profile selector, automation mode selector, editable action list, execution controls, lifecycle indicator, and collapsible activity log. Frequently used settings are immediately accessible; advanced controls appear only when relevant.

### 4.2 Action editor

| Field | Purpose |
| --- | --- |
| Enabled | Temporarily disable an action without deleting it. |
| Input type | Keyboard or mouse. |
| Input target | Key, shortcut, or mouse button. |
| Timing | Interval or sequence delay. |
| Hold duration | Duration before releasing the input. |
| Position | Current cursor or fixed coordinates. |
| Repeat configuration | Execution count or continuous repetition, where applicable. |

Actions should be editable while automation is stopped. The initial implementation should avoid modifying an active execution plan in place.

### 4.3 Visual design

Restrained visual language with neutral backgrounds, readable typography, compact spacing, and clear execution controls. A warm amber accent is proposed for Otto's identity. Running, paused, and faulted states must use both text and visual indicators (never color alone). Supports light and dark themes, keyboard navigation, and common Windows display scaling configurations.

### 4.4 System tray

Tray menu items: Open Otto, Start automation, Pause automation, Stop automation, Settings, Exit Otto. Minimizing or hiding the window must not terminate active automation. Explicitly exiting initiates the approved shutdown and cleanup procedure.

## 5. Automation modes

### 5.1 Interval mode

Each action executes repeatedly on its own independent deadline grid without separate worker threads. Simultaneous due actions are processed in deterministic order based on deadline and action index.

### 5.2 Sequence mode

Executes a predefined ordered series of actions with interruptible delays and holds. A sequence may run once, repeat a specified count, or continue until stopped.

### 5.3 Scheduled mode

Allows automation to begin at a specified local date/time with one-time, daily, and weekday recurrence. Requires explicit handling of DST, clock changes, missed executions, sleep, and session locking. Otto must not silently execute a backlog of missed scheduled actions after resume.

### 5.4 Timing precision

Otto is not a real-time OS component. It provides consistent timing under normal desktop conditions while acknowledging Windows scheduling, CPU contention, power management, and target application latency.

## 6. Technology stack

| Component | Technology | Status |
| --- | --- | --- |
| Programming language | Rust | Approved |
| Build system | Cargo | Implemented |
| GUI | egui / eframe | Provisional (pending P3-0 gate) |
| Windows integration | `windows` crate | Planned |
| Keyboard and mouse injection | Win32 `SendInput` | Planned |
| Global hotkeys | Win32 `RegisterHotKey` | Planned |
| Monitor discovery | Win32 display APIs | Planned |
| Configuration | JSON with Serde | Planned |
| System tray | `tray-icon` or native equivalent | Provisional |
| Threading | Rust standard library | Approved |
| Synchronization | `Mutex`, `Condvar`, channels | Approved |
| Testing | Rust built-in test framework | Implemented |
| Dependency auditing | `cargo-audit` | Planned release gate |
| Distribution | Standalone Windows executable | Planned |

## 7. System architecture

Modular monolithic architecture inside one Rust crate with clear module boundaries (`app`, `automation`, `scheduler`, `input`, `input/win`, `display`, `hotkeys`, `profiles`, `tray`, `logging`, `ui`).

### 7.1 Dependency direction

The automation engine (`automation`, `scheduler`) must not depend on egui or the `windows` crate. Platform access goes through small traits (`InputSink`, `Clock`, `DisplayProvider`). Windows-specific implementations must not leak OS types into the core domain model.

## 8. Keyboard input subsystem

- **Representation:** 107 ordinary keys + 8 left/right modifiers = **115 distinct keyboard input identities** (strongly typed Rust enums, never arbitrary strings or raw VK codes).
- **Chords:** Primary key + zero or more modifiers, or a standalone modifier. Preserves left/right modifier identity and deterministic canonical ordering. Combining both sides of the same modifier in one chord is intentionally unsupported in the initial release.
- **Execution order:** Modifiers pressed in canonical order before the primary key; primary key released first, followed by modifiers in reverse order.
- **Hold durations:** Zero = normal press. Nonzero = held for configured duration up to **1 hour** maximum, always interruptible by cancellation.
- **Keyboard layout behavior:** Distinguishes logical keyboard input operations from Unicode text insertion (out of initial scope).

## 9. Mouse input subsystem

Supports left, right, and middle mouse buttons, double-clicks, repeated clicks, and button holds.

- **Position modes:** Current cursor position or fixed screen coordinates (optional cursor restoration accounting for recent physical cursor movement).
- **Ownership:** Same conservative tracking and cleanup guarantees as keyboard holds. Failed releases remain tracked as unresolved.
- **Limitations:** Coordinate-based clicks do not target application semantics.

## 10. Multi-monitor and display subsystem

- Supports multiple monitors including negative virtual-desktop coordinates.
- Discovers bounds, scaling, orientation, primary status, and stable identity (not display index alone).
- Internal coordinates use physical virtual-desktop pixels; saved positions store monitor identity + monitor-relative coordinates.
- Visual position picker must capture selection without activating the underlying window.
- Topology changes trigger target revalidation; missing targets must never silently redirect to another monitor.

## 11. Scheduler design

- Monotonic clock for interval and sequence timing (separate from calendar wall-clock scheduling).
- Deadline-based grid: $D_n = T_0 + nI$ to prevent systematic drift from execution overhead.
- Missed deadlines are skipped (no burst catch-up after sleep/contention).
- Single engine owner coordinates dispatch; overlapping conflicting ownership is conservatively avoided.
- All waits (intervals, sequence delays, holds, repetitions) are interruptible via `Mutex` + `Condvar`.

## 12. Automation lifecycle

States: `Idle`, `Running`, `Paused`, `Stopping`, `Faulted`.

- **Start:** Validates profile, actions, timing, display targets, input conflicts, and emergency hotkey availability before starting.
- **Pause:** Suspends new dispatch. Proposed initial policy releases active held inputs (pending P2 review).
- **Stop:** Cancels active generation and initiates cleanup; never reports `Idle` until cleanup completes or `Faulted` is reported.
- **Faulted:** Preserves unresolved held-input state and prevents restarting until recovery succeeds.

## 13. Threading and concurrency

Three long-lived threads:
1. **UI thread:** Render UI, edit profiles, send commands, read snapshots.
2. **Engine thread:** Exclusively owns scheduling, input dispatch, held-input tracking, and cleanup.
3. **Message thread:** Global hotkeys, power events, session events, display changes.

Uses standard-library channels, `Mutex`, `Condvar`, and unique run generations to fence stale work. No async runtime. Strict lock ordering; locks are never held across UI calls, channel ops, or thread joins.

## 14. Emergency cancellation and input safety

1. User requests stop (global hotkey, UI control, or tray command).
2. Active generation is canceled and engine notified.
3. Dispatch acknowledgment completes (in-flight dispatch finishes or is refused; canceled generation cannot dispatch again).
4. Held-input cleanup releases tracked keys/buttons in reverse acquisition order.
5. Final state published (`Idle` if cleanup succeeds, `Faulted` if unresolved input remains).

Latency targets (normal desktop conditions):
- Request latency: `< 10 ms`
- Dispatch acknowledgment latency: `< 100 ms`
- Additional cleanup latency: `< 100 ms`

Partial dispatch preserves the confirmed accepted count; invalid sink responses fail closed. Physical input cannot be isolated from synthetic input at the OS level and must be documented honestly.

## 15. Global hotkeys

- Default proposed bindings: **F8** (Start / Pause / Resume), **F9** (Emergency stop).
- Uses Win32 `RegisterHotKey` (no global keyboard/mouse hooks).
- Automation must not start if the emergency stop hotkey cannot be registered.
- Static validation and runtime guards prevent synthetic hotkey recursion. Emergency stop always takes priority.

## 16. Profile and configuration system

- JSON format (Serde), schema-versioned. Newer unsupported versions must not be silently overwritten.
- Default location: `%LOCALAPPDATA%\Otto\config.json`.
- Portable mode: explicit `portable.flag` next to `Otto.exe` (`config.json` in same directory). Never silently switch modes.
- Unwritable directories continue in-memory with a persistent warning and disabled autosave.
- Atomic writes (temp file + replace). Imported profiles are untrusted data, validated identically, and never auto-start automation.

## 17. Logging and observability

Bounded in-memory activity log distinguishing **dispatch acceptance** from target-application processing. Logs must never contain typed text or sensitive data beyond configured key names. Disk logging disabled by default.

## 18. Performance requirements

| Metric | Design target |
| --- | --- |
| Release executable | `< 10 MB` (preferred `≤ 8 MB`) |
| Idle memory | `< 30 MB` visible idle working set |
| Cold startup | `< 1 s` first interactive frame |
| Idle CPU | `≤ 0.5%` visible idle average |
| Tray CPU | `≤ 0.1%` minimized average |
| Stop acknowledgment | `< 100 ms` normal operating conditions |

`egui`/`eframe` must pass the **P3-0 GUI performance gate spike** before substantial GUI work proceeds.

Approved release profile:
```toml
[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
panic = "unwind"
```

## 19. Security and privacy

- Fully local: no telemetry, no network crates, no external services.
- Runs without administrator privileges; reports UAC/UIPI limitations rather than bypassing them.
- No global keyboard/mouse hooks.
- Minimal dependencies with documented justifications and `cargo audit` gate.
- Imported profiles cannot execute scripts or arbitrary commands.

## 20. Testing strategy

- Deterministic unit and integration tests using mock clocks and `MockInput`.
- Any test generating real input must be behind `windows-integration` **and** `#[ignore]`. `cargo test` and `cargo test --all-features` must never generate real input.
- Standard verification suite (`scripts/check.ps1`): `cargo fmt --all -- --check`, `cargo check --all-targets --all-features`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test`, `cargo test --all-features`, `cargo build --release`.
- Manual Windows matrix (Windows 10 22H2 / 11, multi-monitor, negative coordinates, mixed DPI, rotation, layouts, hotkeys, lifecycle, sleep/lock, storage, failures).
- Minimum 8-hour soak test before release.

## 21. Error handling

Typed Rust errors for structured recovery, mapped to clear actionable UI messages (invalid interval, invalid hold, hotkey conflict, missing monitor, dispatch failure, partial dispatch, cleanup failure, configuration failure, unsupported schema version).

## 22. Distribution and release

Standalone `Otto.exe` (optional ZIP with license, docs, portable-mode instructions), icon, version metadata, DPI-awareness manifest. Unsigned executable SmartScreen warning documented honestly (no paid code-signing in zero-cost scope).

## 23. Development roadmap

See [../ROADMAP.md](../ROADMAP.md) for authoritative package statuses:
- **Phase 0:** Foundation (Reviewed at `40cb37f`)
- **Phase 1:** Native input engine (In progress: P1-1, P1-2, P1-3 reviewed; P1-4 and P1-5 pending authorization)
- **Phase 2:** Scheduler and cancellation (Planned)
- **Phase 3:** Graphical interface (Planned; gated by P3-0)
- **Phase 4:** Display management (Planned)
- **Phase 5:** Global hotkeys and tray (Planned)
- **Phase 6:** Advanced automation (Planned)
- **Phase 7:** Release preparation (Planned)

## 24. Risk register

| Risk | Severity | Mitigation |
| --- | --- | --- |
| Stuck keyboard or mouse inputs | High | Ownership tracking, cancellation, explicit cleanup failures. |
| Stale actions after cancellation | High | Generation fencing and dispatch acknowledgment. |
| Unresponsive shutdown | High | Bounded waiting and explicit unconfirmed-cleanup reporting. |
| Synthetic hotkey recursion | High | Static validation and runtime conflict checks. |
| Incorrect multi-monitor coordinates | High | Physical-coordinate model and display validation. |
| Missed actions after sleep | Medium | Skip obsolete deadlines and require safe resumption. |
| GUI memory overhead | Medium | Early GUI performance gate and native fallback. |
| Timing inconsistency | Medium | Monotonic deadlines and measured scheduling behavior. |
| Corrupted configuration | Medium | Validated schema and resilient file replacement. |
| Target applications reject input | Medium | Document Windows limitations and report dispatch results. |
| Dependency vulnerabilities | Medium | Minimal dependencies and security auditing. |
| Unsigned executable warnings | Medium | Transparent release documentation. |
| Excessive feature expansion | Medium | Explicit work-package authorization and defined non-goals. |

## 25. Future development opportunities (not authorized)

Macro recording, conditional actions, window-relative coordinates, application-specific profiles, mouse movement paths, additional input types, CLI, advanced scheduling, accessibility improvements, local automation API.

## 26. Definition of done (v0.1.0)

All 15 release criteria satisfied: keyboard/mouse automation, interval/sequence/scheduled modes, multi-monitor/mixed-DPI verification, global hotkeys & emergency stop, generation fencing, cleanup failure handling, profile CRUD/import/export, tray & graceful shutdown, safe default test suite, Windows compatibility matrix, performance measurements, ≥ 8 h soak test, dependency/security review, standalone executable launch, documentation & release artifacts.

## 27. Current implementation status

As of the latest reviewed state:
- **Latest reviewed commit:** `3cec59d` (`feat: add input dispatch abstraction and held-input tracking`)
- **Supported keyboard identities:** 115 (107 keys + 8 left/right modifiers)
- **Passing tests:** 46 unit tests + 1 smoke test = **47 passed** (`cargo test` and `cargo test --all-features`)
- **External dependencies:** 0
- **Phase status:**
  - Foundation (Phase 0): Reviewed (`40cb37f`)
  - P1-1 Project skeleton: Reviewed (`311f491`)
  - P1-2 Keyboard model and validation: Reviewed (`39078c0`)
  - P1-3 Input dispatch abstraction and held-input tracking: Reviewed (`3cec59d`)
  - P1-4 Win32 keyboard `SendInput` backend: Pending authorization
  - Graphical interface: Pending (gated by P3-0)

## 28. Design assumptions and outstanding decisions

| Decision | Status |
| --- | --- |
| Amber visual identity | Proposed |
| Illustrated main-window layout | Proposed |
| Profile configuration schema | Illustrative |
| Pause releases held inputs | Proposed, pending P2 review |
| Editing disabled during execution | Proposed |
| Cursor restoration interaction policy | Requires implementation design |
| Future feature candidates | Not authorized |
| egui as final GUI framework | Pending P3-0 performance gate |
