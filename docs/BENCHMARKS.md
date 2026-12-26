# Otto v0.1.0 — Measured Release Benchmarks & Audit

All numbers below were measured directly on this Windows machine against the release build of **Otto v0.1.0** (after **P7-1**, `assets/otto.manifest` + `VS_VERSION_INFO` + `assets/otto-app-icon-compact.ico`). No numbers are estimated or extrapolated.

## 1. Binary, Startup & Idle Footprint

| Metric | Design Target | Measured (v0.1.0 Release) | Status |
| --- | --- | --- | --- |
| Release executable (`target\release\Otto.exe`) | `< 10 MB` (pref `<= 8 MB`) | **`862,208 bytes`** (`842.0 KiB` / `0.82 MiB`) | PASS |
| Cold startup to `MainWindowHandle` | `< 1 s` | **`251 ms`** | PASS |
| Visible idle working set (`WorkingSet64`) | `< 30 MB` | **`16.84 MB`** (`17,653,760 bytes`) | PASS |
| External crates | Minimal, no GUI/async/net | **`windows = "0.62.2"` only** (`16` transitive crates) | PASS |
| `cargo audit` (`0.23.0`, 1,691 advisories) | 0 known vulnerabilities | **`EXIT=0` (0 advisories)** | PASS |

### Embedded Version Metadata (`target\release\Otto.exe`)
- `ProductName`: `Otto`
- `FileDescription`: `Otto - Lightweight Windows Keyboard and Mouse Automation`
- `FileVersion`: `0.1.0`
- `ProductVersion`: `0.1.0`
- `OriginalFilename`: `Otto.exe`
- `LegalCopyright`: `MIT License`
- Manifest: `assets/otto.manifest` (`PerMonitorV2` DPI awareness with `true/pm` fallback, `asInvoker`, Common Controls v6, Windows 10/11 compatibility GUIDs)

## 2. Cancellation Latency & Interval Jitter (`tests/latency.rs`, Release)

Command: `cargo test --release --test latency -- --nocapture` (`MockInput` + `MonotonicClock`, zero real input).

| Metric | Design Target | Min | Median | Max | Status |
| --- | --- | --- | --- | --- | --- |
| Cancel **request** latency (20 iters, mid-hold `Ctrl+Shift+S`) | `< 10 ms` | `0.005 ms` (`5 µs`) | `0.008 ms` (`7 µs`) | **`0.021 ms` (`21 µs`)** | PASS |
| Cancel **ack** latency | `< 100 ms` | `0.012 ms` (`12 µs`) | `0.026 ms` (`25 µs`) | **`0.167 ms` (`167 µs`)** | PASS |
| Cancel **cleanup** latency | `< 100 ms` | `0.001 ms` (`0 µs`) | `0.001 ms` (`0 µs`) | **`0.021 ms` (`20 µs`)** | PASS |
| Interval jitter overshoot (10 ticks @ `20 ms`, default Windows timer) | Best-effort (no RTOS claim) | `1.196 ms` | `7.028 ms` | `13.896 ms` | Measured |

## 3. Safe Live Windows Integration Tests (`tests/windows_integration.rs`)

Command:
`cargo test --all-features --test windows_integration -- --ignored --nocapture real_display_enumerate_monitors real_hotkey_register_and_shutdown real_mouse_query_cursor_and_bounds`

| Test | Result | Notes |
| --- | --- | --- |
| `real_display_enumerate_monitors` | **PASS** | Dual monitor: `\\.\DISPLAY1` (`0,0`, `1920x1080`, primary, 96 DPI) + `\\.\DISPLAY2` (`-1920,-58`, `1920x1080`, 96 DPI) |
| `real_mouse_query_cursor_and_bounds` | **PASS** | Virtual desktop `(-1920,-58, 3840x1138)`, live cursor `(-692, 434)` |
| `real_hotkey_register_and_shutdown` | **PASS** | Temporary `Ctrl+Alt+Shift+F24` registered & cleanly unregistered |
| `real_send_input_f24_tap` | **Not run (manual)** | Injects real keyboard input; requires deliberate user invocation |

## 4. Security & `unsafe` Audit Summary
- **559** total `unsafe` blocks across 12 platform/UI files — all covered with `// SAFETY:` comments after **P7-1** tightening.
- Core engine (`src/automation/`, `src/scheduler/`, `src/input/key.rs`, `src/input/keyboard.rs`, `src/input/mouse.rs`, `src/profiles/`, `src/logging/`) enforces `#![forbid(unsafe_code)]`.
- Zero global keyboard or mouse hooks (`RegisterHotKey` + focused popups only).
- `panic = "unwind"` preserved in `[profile.release]`.
- `ShutdownComplete` → `join()` window documented in `docs/ARCHITECTURE.md` §4 (thread stack teardown only).

## 5. Remaining Manual Release Checks (Not Claimed Verified)
- `real_send_input_f24_tap` against a controlled test target.
- **≥ 8-hour soak test** (memory growth, CPU usage, timing drift, log retention, shutdown cleanup).
- Manual Windows compatibility matrix: Windows 10 22H2, mixed DPI (`100%/150%/200%`), portrait orientation, non-US keyboard layout, sleep/resume/session-lock, and unwritable/portable directory.
- Light & Dark UI screenshots for `README.md`.
- Unsigned executable note: Microsoft Defender SmartScreen warnings are expected for unsigned zero-cost releases; do not instruct users to disable security protections.
