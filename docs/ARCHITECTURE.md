# Architecture

Status: **planned** (Phase 0 design; nothing is implemented or verified).

## 1. Layout
Single crate (lib + bin) with modules; split into a workspace only if boundaries demand it.

```
src/
  main.rs        entry, wiring
  app/           command/event types between UI and engine, state snapshot
  ui/            egui views (only module importing egui/eframe)
  automation/    action model, validation, lifecycle, runner   (no Win32, no GUI)
  scheduler/     deadline logic, Clock trait                   (no Win32, no GUI)
  input/         InputSink trait, held-input tracker, mock; win/ = SendInput
  display/       DisplayProvider trait, coordinate math; win/ = monitor APIs, picker
  hotkeys/       RegisterHotKey thread
  profiles/      serde schema, migrations, storage, import/export
  tray/          tray-icon
  logging/       bounded ring buffer
tests/           deterministic tests; tests/windows_integration (feature-gated)
```

**GUI independence:** the engine exposes a plain Rust API (`Command` in, `Snapshot`/events out, no framework types). `ui/` is a thin adapter; replacing egui with native Win32 controls must not touch `automation`, `scheduler`, `input`, `display` (core), `profiles`.

### Keyboard model and separation of concerns (P1-2)
- `input::key` defines `Key`, `Modifier` (left/right), validated `Modifiers` and `KeyChord`; `input::keyboard` defines `KeyboardAction` (chord + hold duration). These are pure and contain no Windows virtual-key codes.
- A `KeyboardAction` describes only the input operation. Repeat counts, intervals, sequence delays, schedules and lifecycle state live in `automation`/`scheduler`.
- A standalone modifier press and a key-with-modifiers chord are distinct representations; a chord without a primary key is unrepresentable. Left+right of one modifier in a chord is rejected as ambiguous.
- Keys are logical keys, not layout-dependent characters or physical scan codes. The Win32 backend (P1-4) alone translates them to `SendInput` data.
- `MAX_HOLD` (1 hour) is a documented safety bound against unit mistakes that would leave a key down, not a technical limit.

### Input dispatch contract and held-input tracking (P1-3)
- `input::event` defines typed `KeyboardInput` (`Key` | `Modifier`) and `InputEvent` (`KeyDown` | `KeyUp`), plus deterministic chord expansion (modifiers pressed in canonical order, primary key last; released in exact reverse).
- `input::sink::InputSink::dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError>` submits ordered batches: `Ok(())` means all accepted; `DispatchError::Failed` means 0 accepted; `DispatchError::Partial { accepted, .. }` means the first `accepted` events (`0 < accepted < len`) were accepted. Acceptance by the OS does not prove the target application processed the input. Sinks do not retry internally.
- `input::held::HeldInputs` tracks confirmed key-downs in acquisition order and removes entries only after confirmed key-ups. Duplicate key-downs and unmatched key-ups are rejected before calling the sink (overlapping-action coordination belongs to the Phase 2 scheduler).
- **Fail-closed on invalid sink responses:** if a sink reports `Partial { accepted, .. }` with `accepted == 0` or `accepted >= batch.len()`, `HeldInputs` does not panic or slice out of bounds; it conservatively retains targeted key-ups and records targeted key-downs as potentially held, returning `HeldInputError::InvalidSinkResponse`.
- **Cleanup (`release_all`):** releases only tracked inputs in reverse acquisition order, one `KeyUp` per tracked input, continuing best-effort on individual failures. Only confirmed releases are removed; unresolved entries stay tracked and return `Err(CleanupError)` so cleanup can never falsely report success. Calling `release_all` again attempts the remaining entries. No `Drop`-based dispatch yet (P2-3).
- **Physical input limitation:** tracking synthetic key-downs does not grant exclusive ownership of physical keys; physical and synthetic input may interact. `MockInput` verifies the contract in memory and does not verify Windows behavior.

### Win32 keyboard `SendInput` backend (P1-4)
- `input::win::translate` (`#![forbid(unsafe_code)]`) exhaustively maps all 115 `KeyboardInput` identities (107 `Key` + 8 `Modifier`) with no wildcard arms to Win32 `VIRTUAL_KEY` codes and `KEYEVENTF_EXTENDEDKEY` flags, preserving left/right modifiers (`VK_L*`/`VK_R*`, with `RightShift` non-extended) and numpad vs top-row distinctions (`NumpadEnter` = `VK_RETURN` + extended, `Enter` = `VK_RETURN` non-extended, `NumpadDivide` = `VK_DIVIDE` + extended).
- `input::win::WinKeyboardSink` implements `InputSink` using Win32 `SendInput` with all `unsafe` confined to `src/input/win/mod.rs` (each block carrying a `// SAFETY:` comment). Zero internal retries.
- Return counts map faithfully to the `sink` contract: `sent == len` → `Ok(())`, `sent == 0` → `DispatchError::Failed` (including `GetLastError`), `0 < sent < len` → `DispatchError::Partial { accepted: sent, .. }`. Impossible `sent > len` values do not panic and return `DispatchError::Partial { accepted: sent, .. }` so `HeldInputs` fails closed.
- A private `RawSendInput` seam allows deterministic unit testing of empty, full, zero, partial, and invalid `> len` responses without sending real input. Real-input integration testing lives in `tests/windows_integration.rs` behind both `#[cfg(feature = "windows-integration")]` and `#[ignore]`.
- **Layout / physical-key limitations:** OEM punctuation keys are mapped to US-layout `VK_OEM_*` codes with `wScan = 0`; the produced character depends on the active Windows keyboard layout. Scan-code injection, physical key positions, and UIPI/secure-desktop restrictions remain out of scope for virtual-key `SendInput`.

### Mouse model and Win32 mouse backend (P1-5)
- `input::mouse` (`#![forbid(unsafe_code)]`, zero Win32) defines `MouseButton` (`Left`, `Right`, `Middle`), `MousePosition` (`Current`, `Fixed { x, y }` supporting negative virtual-desktop coordinates), `MouseAction` (reusing `MAX_HOLD` and carrying `restore_cursor`), `MouseEvent` (`ButtonDown`, `ButtonUp`, `MoveTo`), `MouseSink` (reusing `sink::DispatchError` with no internal retries), and `HeldMouseButtons` (conservative duplicate/unmatched rejection, fail-closed on invalid `Partial` counts, best-effort reverse-order `release_all`).
- `input::win::mouse_math` (`#![forbid(unsafe_code)]`) converts virtual-desktop `(x, y)` and `VirtualDesktopBounds` to Win32 `[0..=65535]` coordinates for `MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` using overflow-safe `i64` arithmetic, clamping out-of-range coordinates and rejecting `width <= 0 || height <= 0`.
- **Cursor-restore policy:** `should_restore_cursor(expected_target, current_pos, tolerance_px)` returns `true` only while the cursor remains within `tolerance_px` of `expected_target` per axis, avoiding overriding recent physical user pointer movement.
- `input::win::mouse::WinMouseSink` implements `MouseSink` via Win32 `SendInput` (`MOUSEINPUT`) with all `unsafe` confined to `src/input/win/mouse.rs` and `// SAFETY:` comments on every block. Virtual-desktop bounds are queried lazily only when a batch contains `MoveTo`, so current-position clicks never depend on screen metrics.
## 2. Decisions
| Topic | Decision |
|---|---|
| OS | Windows 10 22H2, Windows 11 (x64) |
| License | MIT |
| Privileges | Never requires administrator |
| GUI | egui/eframe, **provisional**, gated by section 8 |
| Config dir | `%LOCALAPPDATA%\Otto` (default) |
| Portable mode | Only if `portable.flag` exists next to `Otto.exe`; config then stored beside the exe |
| Cost | No paid dependencies/services/infrastructure |
| Panics | `panic = "unwind"` retained (needed for cleanup guards) |
| Hooks | No global keyboard/mouse hook (separate approval required) |

### Configuration storage
- Mode is decided once at startup solely by presence of `portable.flag`. Never inferred from permissions.
- Files: `config.json` (settings + profiles), written to a temp file in the same directory then atomically replaced.
- **Directory not writable** (or cannot be created): Otto shows a persistent, plain-language warning naming the directory and mode, continues running with in-memory settings, disables autosave, and offers Export to save elsewhere. It never silently falls back to the other location. In portable mode the message suggests moving Otto to a writable folder or removing `portable.flag`.
- **Unreadable/corrupt file:** renamed to `config.json.bad-<timestamp>`, defaults loaded, user warned. Newer `schema_version` than supported: opened read-only, not overwritten.
- Logs are memory-only (bounded), not written to disk by default.

## 3. Threads and state
1. **UI thread**: renders; sends `Command`s; reads snapshots. Never blocks on the engine.
2. **Engine thread**: owns scheduler state and the `InputSink`; the only thread that dispatches input.
3. **Message thread**: hidden window, `RegisterHotKey`, power/session/display notifications; forwards events.

Communication: one shared `Control` object (below) plus std `mpsc` for commands/events; snapshot behind a short `Mutex`. No async runtime. Lifecycle: `Idle → Running ⇄ Paused → Stopping → Idle`, plus `Faulted`.

## 4. Cancellation, acknowledgment and shutdown design

An atomic flag alone does not provide these guarantees. The authoritative state is mutex-protected.

**Control object** (shared via `Arc`):
- `state: Mutex<ControlState { run_gen, cancelled_gen, paused, shutdown, acked_gen, phase }>` plus a `Condvar`. This is the single source of truth. There is no separate atomic generation field.
- Optional `cancel_hint: AtomicBool`, a *hint only*, set by `request_cancel` so tight non-waiting code paths can skip work early. Correctness never depends on it: a stale `false` is harmless because the dispatch gate (below) always re-checks the mutex state, and a stale `true` only causes an early, safe re-check. It may be omitted if not needed.

**Interruption vs. waiting predicate.** `Condvar::wait_timeout_while` keeps waiting while its closure returns `true`, so the closure is the *keep-waiting* predicate, the negation of the *interrupt* predicate. Illustrative pseudocode (not an implementation authorization):

```rust
fn should_interrupt(s: &ControlState, run_gen: u64) -> bool {
    s.shutdown || s.paused || s.cancelled_gen >= run_gen || s.run_gen != run_gen
}

enum WaitOutcome { Deadline, Paused, Cancelled, Shutdown, Superseded }

fn wait_until(ctl: &Control, deadline: Instant, run_gen: u64) -> WaitOutcome {
    let mut s = ctl.state.lock();
    loop {
        if let Some(o) = classify(&s, run_gen) { return o; }   // checked under the lock BEFORE sleeping
        let now = clock.now();                                  // monotonic
        if now >= deadline { return WaitOutcome::Deadline; }
        let remaining = deadline - now;                         // recomputed on every pass
        // keep waiting while NOT interrupted; returns on notify, timeout or spurious wake
        let (g, _timeout) = ctl.cv.wait_timeout_while(s, remaining, |st| !should_interrupt(st, run_gen));
        s = g;                                                  // loop: re-classify, recompute remaining
    }
}
```

- **Remaining time** is recomputed from the monotonic clock after every wake, so spurious wakeups and early notifications never extend or shorten the deadline.
- **Spurious wakeups** are handled because the loop re-evaluates `classify` and the deadline; `wait_timeout_while` also re-tests its predicate internally.
- **Outcomes** are distinguished in a fixed priority order: `Shutdown` > `Cancelled` > `Superseded` (run_gen changed) > `Paused` > `Deadline`. Pause returns control to the engine so it can release held inputs per policy and wait for resume; resume bumps nothing about cancellation.
- **Lost wakeups** are impossible because every state change (cancel, pause, resume, shutdown, new run) happens while holding the same mutex and is followed by `notify_all`, and the waiter checks `classify` under that mutex before it sleeps.
- **Lifecycle notifications:** every transition that changes `ControlState` calls `notify_all`; the engine thread is the only one that changes `phase`.
- No `thread::sleep` in the engine; all delays (intervals, sequence delays, hold durations) use `wait_until`. Only an individual `SendInput` call is non-interruptible.

**Three distinct operations (the UI and hotkey thread never wait for dispatch):**

1. `request_cancel(run_gen)` – callable from any thread, **non-blocking**, bypasses the ordinary command queue. Locks `state`, sets `cancelled_gen = max(cancelled_gen, run_gen)` (idempotent), `notify_all`, unlocks. O(1), no I/O, nothing called while locked. This is the only thing the hotkey thread and UI Stop do synchronously. It returns immediately; its completion is the *request*.
2. **Engine acknowledgment.** The engine observes the cancellation (its wait returns `Cancelled`, or the next dispatch gate refuses). The **dispatch gate** is a `Mutex<()>` taken only by the engine thread around each `SendInput`, plus the state check: *lock state; if cancelled/paused/superseded/shutdown → refuse; else dispatch*. Because `cancelled_gen` is mutated under the same state mutex that the gate holds across the check-and-dispatch decision, a dispatch either committed before the request was recorded or is refused. When the engine has finished or refused any in-flight dispatch it sets `acked_gen = run_gen` (under the state mutex) and publishes `Acknowledged`. **Acknowledgment guarantee:** after `Acknowledged(run_gen)` is published, no automation dispatch begins for that generation (or any older one). Cleanup dispatch (releasing `HeldInputs`) is exempt.
3. **Cleanup and final state.** The engine releases all held inputs (it alone owns `HeldInputs` and the `InputSink`), then publishes `phase = Idle` (or `Faulted`) via a snapshot/event.

Between the request and `Acknowledged` the maximum delay is one in-flight `SendInput`; this is why the request path never waits on it.

**UI reporting:** the UI shows "Stopping…" after the request and only shows "Stopped" after it receives the engine's final `Idle` state (cleanup complete). It never reports cancellation complete on request alone, and it may show "Acknowledged, releasing inputs…" in between.

**New runs:** Start is rejected or queued until `phase == Idle`; a new run allocates `run_gen + 1` only then, so no run overlaps the previous run's cleanup. Start/Pause events carry the generation they target and cannot restart a canceled generation.

**Stale actions:** queued items carry their generation; the gate refuses any item whose generation is not the current, non-canceled run, and the engine drops them.

**Duplicate stops:** `request_cancel` is idempotent (`max`). Phase changes happen only in the engine through one transition function with a legal-transition table; stop in `Idle`/`Stopping` is a logged no-op.

**Latencies (measured separately in P2-4 and P5-3):**
| Latency | From → to | Target |
|---|---|---|
| Request | trigger (hotkey message / UI click) → `cancelled_gen` recorded | < 10 ms |
| Acknowledgment | trigger → `Acknowledged` published (worst case waits for one `SendInput`) | < 100 ms (project target) |
| Cleanup | acknowledgment → held inputs released and `Idle` published | reported separately; target < 100 ms additional |

**Bounded shutdown (exclusive engine ownership preserved).** Rust's `JoinHandle::join` has no timeout, so shutdown does not join with a timeout. Instead:
1. The caller (UI exit path, never the hotkey thread) runs `request_cancel` and sets `shutdown = true` with `notify_all`.
2. The engine, on seeing `shutdown`, refuses new dispatch, releases held inputs itself, then sends a completion message (`ShutdownComplete`) on a channel and exits its loop.
3. The caller waits with `Receiver::recv_timeout` (e.g. 2 s) for `ShutdownComplete`. Only after receipt does it `join()` the already-finishing thread (which will not block meaningfully). The remaining window between sending `ShutdownComplete` and thread return is strictly limited to thread stack teardown with zero input dispatch or cleanup work left. The UI event loop stays responsive: exit is a two-step "Stopping…" state, not a blocking call on the UI thread beyond that bounded timeout; the hotkey thread never waits.
4. **If the timeout elapses** (engine unresponsive, e.g. stuck in a blocking OS call): Otto reports "Otto could not confirm that all inputs were released" and exits the process (or stays open if the user chooses). **No other thread dispatches cleanup input**; engine-thread ownership of input dispatch and held-input tracking is never shared. Cleanup is then **not guaranteed**, exactly as for forced termination. The distinction is recorded in the log/exit message: *clean shutdown* (`ShutdownComplete` received) versus *forced exit* (timeout).

## 5. Input cleanup guarantees (best effort)
`HeldInputs` records every key/button Otto pressed and not yet released. Cleanup releases only those.

| Event | Cleanup | Guarantee |
|---|---|---|
| Normal shutdown | `request_cancel` + `shutdown`; engine releases all and sends `ShutdownComplete` (§4) | Expected to release; verified by tests with mock (real input manual) |
| Explicit cancel / e-stop | release all after acknowledgment | Expected to release |
| Recoverable dispatch error (partial/failed `SendInput`) | release what was recorded, mark action failed, log, pause or stop per setting | Best effort: the release itself may fail; reported to user |
| Engine unresponsive at shutdown (timeout) | none; no other thread dispatches cleanup | **No guarantee**; reported as forced exit |
| Worker panic with unwinding | Drop guard on engine thread releases held inputs, state → `Faulted`, UI notified | Best effort; not guaranteed if the panic occurs inside the guard or while the thread is aborted |
| Forced process termination (Task Manager, `TerminateProcess`) | none possible | **No guarantee.** A key may remain logically down until the user presses/releases it. Mitigation: documentation, short hold durations. |
| OS crash/power loss | none | Input state resets with the OS; not applicable |

Cleanup guards must not be described as a guarantee beyond the cases marked "expected".

## 6. Hotkey recursion prevention
**Limits of `RegisterHotKey`:** it is system-wide, matches on the modifiers+key state the system believes is current, and synthetic input that goes through the system input queue can match a registered hotkey. It also cannot be registered if another app owns it, and it reports only key-down. Physical modifiers held by the user combine with synthetic keys (user holding Ctrl while an automation sends `F9` could form Ctrl+F9). Otto cannot fully control the user's physical keyboard.

**Conservative strategy (no hooks):**
1. **Registration conflicts:** registration failures are reported with the specific key and "already used by another program"; control hotkeys must be unique among themselves.
2. **Static conflict check** on every profile edit and before Start. An automation is rejected if, for any keyboard action in any enabled sequence/interval, the *effective chord* matches a registered control hotkey. Effective chord evaluation considers:
   - the action's own modifiers + key, and
   - modifiers that may be logically down at the time: held by earlier actions in the same sequence (hold durations or unmatched key-downs), by other interval actions with holds that can overlap in time (conservatively: any enabled interval action with a non-zero hold is assumed possibly overlapping), and Otto-tracked held inputs.
   - For control hotkeys with modifiers (e.g. Ctrl+Shift+F9) a conflict exists if the action's key equals the hotkey key and the set of possibly-held modifiers can be a superset of the hotkey's modifiers.
   - A bare-key control hotkey (F8/F9) conflicts with any action sending that key regardless of modifiers.
3. **Message:** e.g. "Action 3 presses F9, which is Otto's Emergency Stop. Change the action key or the Emergency Stop shortcut." Start is blocked until resolved.
4. **Runtime guard:** the engine refuses (and logs) any dispatch whose key chord matches a registered control hotkey even if validation was bypassed (e.g. imported JSON). Hotkey events received while the engine is mid-dispatch of a keyboard action are logged with a "possibly synthetic" warning; the **emergency stop is always honored**: a hotkey event that might be synthetic is only logged with a warning and never causes the emergency stop to be ignored, delayed or filtered. Runtime conflict checks **fail safe**: if the engine cannot determine whether a chord is safe, it refuses the dispatch (and logs why) rather than sending it. Start/Pause events are applied only according to lifecycle state and carry a target generation; they can never restart or resume a canceled generation (a new run requires `Idle`, §4). The hotkey thread calls the non-blocking `request_cancel` directly, bypassing the command queue.
5. **E-stop preserved while running:** the emergency stop registration is held for the lifetime of the app (not only while running); changing it to a conflicting binding is rejected; if registration is lost/failed, Start is blocked and the UI says so. A secondary UI Stop and tray Stop always remain available.
6. Start/Pause hotkeys received during `Stopping` are ignored; duplicates are coalesced.

**Residual limitations (documented):** physical modifiers held by the user can change an effective chord at runtime in ways that cannot be predicted statically; the runtime guard only checks Otto-known state. Applications may suppress or consume keys. If unconditional detection of the physical keyboard becomes necessary, a low-level hook would require separate approval.

## 7. Scheduler, display, interval rules
Unchanged from REQUIREMENTS.md section 3 (deadline grid, skip missed ticks, `(deadline, index)` ordering, monotonic clock, `Clock` trait with fake clock in tests). Display: per-monitor-v2 DPI via manifest; internal physical virtual-desktop coordinates; stored as monitor id + relative offset; validated against topology on each run and on `WM_DISPLAYCHANGE`; never redirected to another monitor. Timer resolution: `timeBeginPeriod(1)` only while running, to be measured (P2-4).

## 8. GUI performance gate (P3-0, before substantial GUI work)
A throwaway spike: eframe `glow` backend, a window with a profile combo, a list of ~10 action rows, a start button and a collapsible log; tray-icon integrated. Measured on Windows 11 release build (`opt-level="s"`, LTO, `codegen-units=1`, `strip`), 3 runs each, machine specs recorded:

| Criterion | Pass threshold |
|---|---|
| Release exe size | < 10 MB (hard), ≤ 8 MB (preferred) |
| Cold start to first interactive frame | < 1 s |
| Idle RAM (window visible, no interaction, 60 s) | < 30 MB working set |
| Idle CPU (window visible, 60 s) | ≤ 0.5% average, no continuous repaint (frame count ≈ 0 when idle; repaints only on input, animation, or ≤1 Hz status update) |
| Minimized/in tray | ≤ 0.1% CPU, working set not larger than visible-idle; no repaint requests |
| DPI | Crisp, correct size at 100/150/200% and when dragged between monitors of different scaling |
| Event-loop integration | tray menu events, hidden-to-tray, and a hotkey/message thread can wake the UI (`request_repaint`) and the UI can be shown/hidden without recreating the process; failure of any = no-go for that mechanism |

Result: pass → continue with egui. Marginal fail → try tuning (repaint policy, drop features, disable unused default features). Hard fail → switch `ui/` to a fallback, since the engine is framework-independent.

**Fallbacks (documented, not implemented):** (a) `native-windows-gui` (safe wrapper over Win32 controls; small, native look, limited maintenance); (b) raw Win32 controls via the `windows` crate (smallest and fully native but most unsafe code and layout effort; accessibility via standard controls is strong); (c) `egui` with `wgpu` is rejected as heavier. The key-capture and picker overlay are native Win32 regardless of GUI.

## 9. Risk register
| Risk | Mitigation | Verify in |
|---|---|---|
| UIPI/secure desktop/games reject synthetic input | Document; surface dispatch failures; never bypass | P1, P7 |
| Multi-monitor/negative coordinates, rounding | Pure conversion, property tests, manual matrix | P4 |
| DPI scaling | PMv2 manifest; 100/150/200% matrix | P4 |
| Timer accuracy (default ~15.6 ms tick) | Measure; `timeBeginPeriod(1)` while running | P2 |
| Emergency cancellation | Section 4 design, measured latencies | P2, P5 |
| Hotkey conflicts / recursion | Section 6 | P5 |
| Exe size, GUI idle cost | Section 8 gate, release profile | P3-0 |
| Tray + eframe loop integration | Gate criterion | P3-0 |
| Abrupt kill leaves keys held | Documented non-guarantee | P7 |
| Config dir unwritable | Section 2 behavior | P6 |

## 10. Dependencies
### Active
| Crate | Version | License | Features | Justification |
|---|---|---|---|---|
| `windows` | `0.62.2` | `MIT OR Apache-2.0` | `Win32_Foundation`, `Win32_Graphics_Dwm`, `Win32_Graphics_Gdi`, `Win32_Graphics_GdiPlus`, `Win32_Security`, `Win32_System_LibraryLoader`, `Win32_System_Power`, `Win32_System_RemoteDesktop`, `Win32_System_SystemInformation`, `Win32_System_Threading`, `Win32_UI_HiDpi`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging` | Minimal Win32 bindings for P1-4/P1-5 `SendInput` / `GetLastError` / `GetSystemMetrics` / `GetCursorPos`, P4-1 `EnumDisplayMonitors` / `GetMonitorInfoW` / `GetDpiForMonitor`, P5-1 `RegisterHotKey` / `UnregisterHotKey` / `GetCurrentThreadId` / message loop, FIX-10 `CreateMutexW` (`Win32_Security`), v0.5.0 `SetThreadExecutionState` keep-awake guard (`Win32_System_Power`), FIX-3 `WTSRegisterSessionNotification` / `WTSUnRegisterSessionNotification` (`Win32_System_RemoteDesktop`), FIX-2 `GetLocalTime` (`Win32_System_SystemInformation`), DWM immersive dark/light title bar & Win11 rounded corners `DwmSetWindowAttribute` (`Win32_Graphics_Dwm`), anti-aliased custom UI rendering via GDI+ (`Win32_Graphics_GdiPlus`), and P3-0 native Win32 UI + `Shell_NotifyIconW` tray (`src/ui/win.rs`, `src/ui/draw.rs`, `src/ui/dropdown.rs`, `src/tray/mod.rs`). No async, network, or external GUI crates enabled. |

### Provisional (not yet added)
`eframe`, `serde`, `serde_json`, `tray-icon`, build-time `winresource`. Date/time library for Scheduled mode decided in P6-2. `cargo audit` required; `cargo-deny` is not installed and not required.
