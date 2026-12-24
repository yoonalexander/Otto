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

## Measurements (Phase 7, with machine specs and date, in docs/BENCHMARKS.md only once measured)
Timing error (p50/p99/max, ≥ 8 h soak); CPU and working set idle/running/minimized; startup; request, acknowledgment and cleanup latency separately (P2-4 harness, P5-3 with real hotkeys); exe size. The GUI spike (P3-0) uses the criteria in ARCHITECTURE.md §8.
