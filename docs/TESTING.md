# Testing

Status: **planned**. No tests exist; no results are claimed.

## Rules
1. Default `cargo test` and `cargo test --all-features` are hermetic: `MockInput`, `FakeClock`, mock display provider. Neither may call `SendInput`, register hotkeys or move the cursor. Mock-based tests are safe to run automatically.
2. Any test that generates real keyboard or mouse input must: require the `windows-integration` feature, be marked `#[ignore]`, be invoked explicitly, print a clear warning and countdown before sending input, and run against a controlled target (a dedicated test window, never the developer's other applications). Because `--all-features` enables the feature but not ignored tests, the `#[ignore]` attribute is mandatory. Run only via
   `cargo test --features windows-integration -- --ignored --test-threads=1`.
3. Quality gate: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo audit`. `cargo-deny` is not used.
4. Concurrency tests for cancellation and shutdown (ARCHITECTURE.md §4) use the fake clock and deterministic hooks in the wait and dispatch gate; no `thread::sleep`-based correctness assertions. They cover: spurious wakeups, request→acknowledgment→cleanup ordering, UI-visible state only `Stopped` after `Idle`, bounded shutdown and the unresponsive-engine forced-exit path.

## Automated coverage (deterministic)
Keyboard/mouse validation; hotkey-conflict validation (bare keys, modifiers, held modifiers across sequences, imported JSON); coordinate conversion incl. negative origins, mixed DPI, portrait; interval drift in simulated hours; simultaneous-due ordering; missed-tick skipping; sequence once/N/infinite; scheduled once/daily/weekday, DST, clock jump, missed run; cancel during wait and during hold; cancel between validation and dispatch; no dispatch after acknowledgment; stale generation rejection; duplicate/rapid start-stop-pause; shutdown without deadlock; held-input release on stop, error, and unwinding panic (mock); `SendInput` partial/failed results (mock); config round-trip, migration, corrupt/invalid/newer-schema files; unwritable config directory and `portable.flag` selection (temp dirs); display disconnection.

## Manual / integration matrix
Real input into a test window; hotkeys while unfocused; conflicts with another program; DPI 100/150/200%; ≥2 monitors incl. left-of-primary and portrait; hot-unplug; sleep/resume; lock/unlock; elevated target (expected failure reported); forced kill while key held (documents the non-guarantee).

## P2-4 Measured Latencies (`MockInput` + `MonotonicClock` baseline)
Measured via `tests/latency.rs` (`cargo test --test latency -- --nocapture` and `cargo test --release --test latency -- --nocapture`) on Windows. **Scope note:** this is the in-memory `MockInput` + `MonotonicClock` baseline only; real hotkey + Win32 `SendInput` latencies are deferred to P5-3.

### Cancellation latencies (20 iterations, mid-hold `Ctrl+Shift+S` interrupted inside `wait_until`)
| Profile | Stage | Min | Median | Max | Project target |
|---|---|---|---|---|---|
| Debug (`test`) | Request | 0.002 ms (2 µs) | 0.007 ms (7 µs) | 0.012 ms (12 µs) | < 10 ms |
| Debug (`test`) | Acknowledgment | 0.003 ms (3 µs) | 0.020 ms (19 µs) | 0.100 ms (99 µs) | < 100 ms |
| Debug (`test`) | Cleanup | 0.000 ms (0 µs) | 0.004 ms (4 µs) | 0.027 ms (26 µs) | < 100 ms |
| Release (`--release`) | Request | 0.000 ms (0 µs) | 0.005 ms (4 µs) | 0.010 ms (10 µs) | < 10 ms |
| Release (`--release`) | Acknowledgment | 0.003 ms (3 µs) | 0.024 ms (23 µs) | 0.042 ms (41 µs) | < 100 ms |
| Release (`--release`) | Cleanup | 0.000 ms (0 µs) | 0.001 ms (0 µs) | 0.013 ms (13 µs) | < 100 ms |

### Interval jitter sanity check (10 ticks @ 20 ms, default Windows timer resolution)
| Profile | Min overshoot | Median overshoot | Max overshoot |
|---|---|---|---|
| Debug (`test`) | 2.044 ms (2043 µs) | 9.050 ms (9050 µs) | 15.691 ms (15690 µs) |
| Release (`--release`) | 1.840 ms (1840 µs) | 7.677 ms (7676 µs) | 15.237 ms (15236 µs) |

Max overshoot (~15.2–15.7 ms) matches the default Windows system timer tick (~15.6 ms); `timeBeginPeriod(1)` evaluation remains scheduled per `docs/ARCHITECTURE.md` §7.

## P3-0 Native Win32 Spike (`windows = "0.62.2"` only)
Representative native Win32 window + built-in controls (Profile combo, Mode combo, 10-row action list, `Start`/`Pause`/`Stop`, `Show/Hide Log`, read-only multiline log) + `Shell_NotifyIconW` system tray (`Open Otto` / `Exit Otto`). Strictly message-driven (`GetMessageW`); zero external GUI crates, zero polling timers, zero real input dispatch.

### Measured automatically (Windows, release build `target\release\Otto.exe`)
| Criterion | Measured value | Gate threshold | Status |
|---|---|---|---|
| Release exe size (`target\release\Otto.exe`) | **127,488 bytes (124.5 KiB / 0.122 MiB)** | < 10 MB (hard), ≤ 8 MB (preferred) | **PASS** |
| Cold start to main window handle (1 run) | **177 ms** (`'Otto (P3-0 Native Win32 Spike)'`) | < 1,000 ms | **PASS** |
| Idle RAM working set (`WorkingSet64`, 2 s–5 s after launch) | **13.38 MB** (flat: 13.38 MB → 13.38 MB) | < 30 MB | **PASS** |
| Idle CPU (3 s delta) | **0%** | ≤ 0.5% | **PASS** |
| `WM_CLOSE` hides to tray (`HasExited` after close) | **`false`** (process stayed alive in tray) | Does not terminate on close | **PASS** |
| Automated headless tests (`cargo test` / `--all-features`) | 116 passed, 0 failed, 4 ignored | Safe, no GUI window opened | **PASS** |

**Gate decision:** **GO — Native Win32 (`windows = "0.62.2"` only).** No `eframe`/`egui` dependency needed.

### Remaining manual desktop polish checks (Phase 7 / interactive)
- 60 s visible & minimized CPU/RAM soak averages
- Mixed-DPI drag across 100% / 150% / 200% monitors (PMv2 manifest queued for P4/P7 polish)
- Interactive tray menu `Open Otto` / `Exit Otto` click verification and clean icon removal (`NIM_DELETE`)

## Phases 3–6 Final Release Binary (P3-4)
| Criterion | Measured value | Gate threshold | Status |
|---|---|---|---|
| Final release exe size (`target\release\Otto.exe`) | **499,200 bytes (487.5 KiB / 0.476 MiB)** | < 10 MB (hard), ≤ 8 MB (preferred) | **PASS** |
| Automated test suite (`cargo test --all-features`) | 156 lib + 2 latency + 1 smoke passed, 4 `windows_integration` ignored | Safe, headless, zero real input | **PASS** |

## Measurements (Phase 7, with machine specs and date, in docs/BENCHMARKS.md only once measured)
Timing error (p50/p99/max, ≥ 8 h soak); CPU and working set idle/running/minimized; startup; request, acknowledgment and cleanup latency separately (P2-4 harness, P5-3 with real hotkeys); exe size. The GUI spike (P3-0) uses the criteria in ARCHITECTURE.md §8.
