# Roadmap

Statuses: planned → implemented → verified → reviewed. Currently authorized work package: **none** (Phase 1 and Phase 2 reviewed and complete; awaiting user direction for Phase 3 / P3-0 GUI performance gate).

## Phase 0 – Foundation: **Reviewed (approved and closed at `40cb37f`)**
- P0-1 Environment inspection, stack evaluation, docs – reviewed.
- P0-R1 Review corrections (decisions, cancellation design, hotkey strategy, cleanup table, GUI gate, license, consistency) – reviewed.
- P0-R2 Final safety contracts (shutdown ownership, condvar semantics, request/ack split, test isolation) – reviewed.

## Phase 1 – Native input engine: **Reviewed (complete)**
- **P1-1 Project skeleton (Reviewed).** Cargo crate, module stubs, release profile (`opt-level="s"`, LTO, `strip`, `panic="unwind"`), `.gitignore`, `windows-integration` feature, check script. *AC:* `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test`, `cargo test --all-features`, `cargo build --release` pass with one smoke test; `scripts/check.ps1` passes; no engine logic; no GUI deps.
- **P1-2 Keyboard model and validation (Reviewed).** Pure `input::key` (keys, left/right modifiers, `KeyChord`) and `input::keyboard` (`KeyboardAction` = chord + hold, `MAX_HOLD`), typed `KeyValidationError`, labels. Repeat counts/intervals/delays are scheduler concerns and are not part of the action. *AC:* unit tests for key categories, chords, duplicate/conflicting modifiers, hold bounds/overflow, labels; no dependencies, no Win32, no real input.
- **P1-3 Input abstraction and held-input tracking (Reviewed).** Typed `KeyboardInput`/`InputEvent`, deterministic chord expansion (`press_events`/`release_events`), `InputSink` + `DispatchError` (preserving partial accepted count), `HeldInputs` (conservative ownership, fail-closed on invalid sink responses, best-effort reverse-order `release_all` with `CleanupReport`/`CleanupError`), and scripted `MockInput`. *AC:* unit tests for expansion, partial dispatch, duplicate/unmatched rejection, invalid sink counts, cleanup failure/retry, and mock isolation; no Win32, no dependencies, no real input. *Review note:* `MockOutcome::AcceptFirst(0)` on a non-empty batch returns `Partial { accepted: 0 }` (handled fail-closed by `HeldInputs`); non-blocking cleanup candidate if touched later.
- **P1-4 Win32 keyboard `SendInput` backend (Reviewed).** `input::win::translate` (pure, `#![forbid(unsafe_code)]`, exhaustive mapping of all 115 `KeyboardInput` identities preserving left/right modifiers, numpad vs top-row, and extended-key flags) and `input::win::WinKeyboardSink` (implements `InputSink` over Win32 `SendInput`, zero internal retries, testable `RawSendInput` seam, fail-closed on invalid `sent > len`). *AC:* partial/failed/invalid results handled (mock-tested); real-input integration test gated behind `windows-integration` + `#[ignore]` (`tests/windows_integration.rs`). *Review note:* Manual ignored real-input test not run yet; `cargo audit` pending online/release gate.
- **P1-5 Mouse model/validation and Win32 mouse backend (Reviewed).** Pure `input::mouse` (`#![forbid(unsafe_code)]`: `MouseButton`, `MousePosition`, `MouseAction` bounded by `MAX_HOLD`, `MouseEvent`, `MouseSink` reusing `DispatchError`, and conservative fail-closed `HeldMouseButtons`), pure `input::win::mouse_math` (virtual-desktop normalization to `[0..=65535]` and `should_restore_cursor` tolerance check), and `input::win::mouse::WinMouseSink` (Win32 `SendInput`, zero internal retries, testable `RawMouseSendInput` seam, lazy virtual-desktop bounds query). *AC:* mock-tested return counts and ownership; real-input/desktop integration tests exist only behind `windows-integration` + `#[ignore]`; `cargo test` and `cargo test --all-features` send no real input. *Review note:* Manual ignored tests and multi-monitor hardware matrix pending P4/manual pass.

## Phase 2 – Scheduler and cancellation: **Reviewed (complete)**
- **P2-1 `Clock`, deadline grid, interval mode, ordering, missed-tick skipping (Reviewed).** `scheduler::clock` (`Clock`, `MonotonicClock`, `FakeClock`) and `scheduler::interval` (`IntervalSpec`, `ScheduleError`, `DueEvent`, `IntervalScheduler` with `#![forbid(unsafe_code)]`, zero Win32/GUI deps). Drift-free `D_n = start + n * interval`, deterministic `(deadline, action_index)` ordering, missed-tick skipping (max 1 event per action with `skipped_ticks`), overflow-safe `u128` nanosecond math. *AC:* zero drift verified across simulated 24 h (86,400 ticks).
- **P2-2 `Control` state, `wait_until`, generations, dispatch gate, request/acknowledgment split (Reviewed).** `automation::control` (`#![forbid(unsafe_code)]`, zero Win32/GUI deps): `Phase`, mutex-protected `ControlState` + `Condvar` (single source of truth), fixed-priority `classify` (`Shutdown > Cancelled > Superseded > Paused`), `wait_until` with `wait_timeout_while` and per-wake remaining-time recomputation, `begin_run` restricted to `Phase::Idle`, generation-checked pause/resume, strict lock-ordered `dispatch_gate` + `acknowledge_cancel`. *AC:* unit tests for lost/spurious wakeup, priority, cancel-before-dispatch, no dispatch after ack, stale gen, duplicate stop, non-Idle Start rejection, and multi-thread wait interruption.
- **P2-3 Lifecycle state machine, pause/resume, bounded shutdown, panic guard (Reviewed).** `automation::engine` (`#![forbid(unsafe_code)]`, zero Win32/GUI deps): `EngineHandle` (exclusive engine-thread ownership of `HeldInputs`/`InputSink`), `IntervalAction`/`IntervalPlan`, `EngineCommand`/`EngineEvent`, pause releases held inputs, cancel acknowledges then cleans up (failure → `Faulted`, blocking restart until `Recover`), `catch_unwind` panic guard, bounded `shutdown(timeout)` returning `ForcedExitTimeout` without unbounded `join()`. *AC:* unit tests for normal cycle, 20-cycle start/stop storm, pause/resume/stop-from-paused, cleanup failure + recovery, unresponsive timeout, and sink panic.
- **P2-4 Timing/latency harness (Reviewed).** `tests/latency.rs` (`#![forbid(unsafe_code)]`, `MockInput` + `MonotonicClock`, zero real input): measures request/acknowledgment/cleanup latencies over 20 mid-hold cancellations (`Ctrl+Shift+S`) and a 10-tick 20 ms interval jitter check. *AC:* actual debug and release measurements recorded in `docs/TESTING.md` (max request 12 µs / 10 µs, ack 99 µs / 41 µs, cleanup 26 µs / 13 µs). Real hotkey/Win32 measurements deferred to P5-3.

## Phase 3 – GUI (planned)
- **P3-0 GUI performance gate spike** (before any real GUI work). *AC:* all criteria in ARCHITECTURE §8 measured and recorded; go/no-go decision documented.
- P3-1 Main window and action list. P3-2 Action editing and validation messages. P3-3 Key capture. P3-4 Controls, log panel, themes. *AC:* basic action configured and started in ≈15 s; idle CPU/RAM within gate.

## Phase 4 – Display (planned)
P4-1 Monitor enumeration + DPI manifest. P4-2 Coordinate conversion (pure, property-tested). P4-3 Position picker. P4-4 Topology change handling. *AC:* tests + manual multi-monitor/DPI matrix.

## Phase 5 – Hotkeys and tray (planned)
P5-1 Hotkey thread and registration errors. P5-2 Conflict validation and runtime guard (ARCHITECTURE §6). P5-3 Emergency stop integration (UI reports complete only after engine `Idle`); request/acknowledgment/cleanup latencies measured with real hotkeys (builds on P2-4). P5-4 Tray and graceful exit. P5-5 Sleep/lock handling.

## Phase 6 – Advanced automation (planned)
P6-1 Sequence mode. P6-2 Scheduled mode (date-time library decision, DST/clock tests). P6-3 Profiles CRUD. P6-4 Storage: `%LOCALAPPDATA%\Otto`, `portable.flag`, unwritable directory behavior, atomic writes, migration, corruption recovery. P6-5 Import/export.

## Phase 7 – Release (planned)
Security review; ≥ 8 h soak; integration matrix; benchmarks; `cargo audit`; UI polish; icon/metadata/manifest; portable `Otto.exe`; reproducible build and release docs.

## Open questions
None blocking P1-1.
