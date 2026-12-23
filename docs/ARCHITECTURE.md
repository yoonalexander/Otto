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

## 4. Emergency cancellation design

An atomic flag alone does not provide these guarantees; the design combines three pieces.

**Control object** (shared via `Arc`):
- `generation: AtomicU64` – current run id. Odd/even not used; "no active run" is `cancelled_gen >= run_gen`.
- `state: Mutex<ControlState { run_gen, cancelled_gen, paused, shutdown }>` with a `Condvar`.
- Atomics mirror `cancelled_gen` for lock-free fast checks, but **the Mutex-protected state is the source of truth**.

**Requesting cancel** (`cancel(run_gen)`, callable from any thread, including the hotkey thread; never blocks on input or the UI):
1. Lock `state`, set `cancelled_gen = max(cancelled_gen, run_gen)` (idempotent), update the atomic mirror, `notify_all`, unlock. Lock hold time is O(1); no I/O, no allocation of consequence, no calls out while locked → no deadlock with the engine or UI.

**Lost wakeups prevented:** every wait is `Condvar::wait_timeout_while` on the same mutex that guards the cancel predicate. The predicate (`cancelled_gen >= my_run_gen || shutdown`) is re-checked under the lock before sleeping and after every wake (spurious wakes included). Cancel mutates state *under that lock* before notifying, so a cancel can never fall between the check and the sleep.

**Uninterruptible waits prevented:** all delays (intervals, sequence delays, repeat delays, key/button hold durations) go through one `Control::wait_until(deadline, gen)` function. No `thread::sleep` in the engine (enforced by review/grep check in P2). Waits are bounded by the earliest of deadline and a cancel/pause/shutdown notification. The only non-interruptible operations are individual `SendInput` calls (microseconds–milliseconds).

**Cancellation between validation and dispatch:** the dispatch gate. Immediately before each `SendInput`, the engine acquires the dispatch lock, re-checks `cancelled_gen < action.gen` and not paused, and dispatches **while holding the dispatch lock**; `cancel()` takes the same lock for its acknowledgment step (below). Therefore every dispatch either happens-before acknowledgment or is refused; no dispatch can begin after acknowledgment. A key-down batch whose matching key-up is still pending is registered in `HeldInputs` before release of the gate so cleanup always sees it.

**Acknowledgment boundary:** `cancel_and_ack(run_gen)` = (a) request as above, then (b) acquire and release the dispatch lock. When (b) returns, any dispatch in flight has finished and any later dispatch will observe the cancellation and refuse. **Acknowledged** means: no new automation input can begin; cleanup (releasing `HeldInputs`) is exempt and runs next. The engine then performs cleanup and transitions to `Idle`.

Three latencies are measured separately (P2-3, P5-2):
| Latency | From → to | Target |
|---|---|---|
| Request latency | trigger (hotkey message / UI click) → `cancelled_gen` set | < 10 ms |
| Acknowledgment latency | trigger → dispatch gate closed (worst case waits for one in-flight `SendInput`) | < 100 ms (project target) |
| Cleanup latency | acknowledgment → all tracked inputs released and `Idle` | reported, target < 100 ms additional |

**Stale actions:** every queued action/timer carries the generation it was created under; the dispatch gate compares it against the current run. A new Start allocates `run_gen + 1` only after the previous run reached `Idle`; leftover work from older generations is dropped, never executed. Command messages carry their intended generation.

**Duplicate/rapid stop:** `cancel` is idempotent (monotonic `max`). State transitions are performed only by the engine thread through a single transition function with a legal-transition table; a stop in `Idle`/`Stopping` is a logged no-op. Start while `Stopping` is queued/rejected until `Idle`.

**Shutdown deadlocks:** shutdown = `cancel_and_ack` + `shutdown=true` + notify, then join the engine thread **with a timeout** (e.g. 2 s). Lock ordering is fixed: `dispatch lock` → `state mutex` is never reversed; no lock is held while sending on channels, joining, or calling into the UI. If the join times out, Otto exits anyway after a final best-effort release performed on the calling thread (documented as best-effort).

**Priority of emergency stop:** the hotkey thread calls `cancel_and_ack` directly, not via the engine's command queue, so it is never queued behind other commands. The UI's Stop uses the same path.

## 5. Input cleanup guarantees (best effort)
`HeldInputs` records every key/button Otto pressed and not yet released. Cleanup releases only those.

| Event | Cleanup | Guarantee |
|---|---|---|
| Normal shutdown | cancel_and_ack, release all, join engine | Expected to release; verified by tests with mock (real input manual) |
| Explicit cancel / e-stop | release all after acknowledgment | Expected to release |
| Recoverable dispatch error (partial/failed `SendInput`) | release what was recorded, mark action failed, log, pause or stop per setting | Best effort: the release itself may fail; reported to user |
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
4. **Runtime guard:** the engine refuses (and logs) any dispatch whose key chord matches a registered control hotkey even if validation was bypassed (e.g. imported JSON). Hotkey events received while the engine is mid-dispatch of a keyboard action are logged with a "possibly synthetic" warning; the **emergency stop is always honored**, never suppressed.
5. **E-stop preserved while running:** the emergency stop registration is held for the lifetime of the app (not only while running); changing it to a conflicting binding is rejected; if registration is lost/failed, Start is blocked and the UI says so. A secondary UI Stop and tray Stop always remain available.
6. Start/Pause hotkeys received during `Stopping` are ignored; duplicates are coalesced.

**Residual limitations (documented):** physical modifiers held by the user can change an effective chord at runtime in ways that cannot be predicted statically; the runtime guard only checks Otto-known state. Applications may suppress or consume keys. If unconditional detection of the physical keyboard becomes necessary, a low-level hook would require separate approval.

## 7. Scheduler, display, interval rules
Unchanged from REQUIREMENTS.md section 3 (deadline grid, skip missed ticks, `(deadline, index)` ordering, monotonic clock, `Clock` trait with fake clock in tests). Display: per-monitor-v2 DPI via manifest; internal physical virtual-desktop coordinates; stored as monitor id + relative offset; validated against topology on each run and on `WM_DISPLAYCHANGE`; never redirected to another monitor. Timer resolution: `timeBeginPeriod(1)` only while running, to be measured (P2-3).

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
Provisional set (each to be justified here when added): `windows` (feature-gated), `eframe`, `serde`, `serde_json`, `tray-icon`, build-time `winresource`. Date/time library for Scheduled mode decided in P6-2. `cargo audit` required; `cargo-deny` is not installed and not required.
