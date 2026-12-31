# Otto v0.5.0 — Measured Release Benchmarks & Audit

All numbers below were measured directly on this Windows machine against the release build of **Otto v0.5.0** (local, awaiting approval to commit/push/tag/publish). No numbers are estimated or extrapolated.

## 1. Binary, Startup & Idle Footprint

| Metric | Design Target | Measured (v0.5.0 Release) | Status |
| --- | --- | --- | --- |
| Release executable (`target\release\Otto.exe`) | `< 10 MB` (pref `<= 8 MB`) | **`1,029,632 bytes`** (`1,005.5 KiB` / `0.98 MiB`) | PASS |
| Cold startup to `MainWindowHandle` | `< 1 s` | **`219 ms`** | PASS |
| Visible idle working set (`WorkingSet64`) | `< 30 MB` | **`19.65 MB`** (`20,602,880 bytes`) | PASS |
| External crates | Minimal, no GUI/async/net | **`windows = "0.62.2"` only** (`16` transitive crates) | PASS |
| `cargo audit` (`0.23.0`, 1,712 advisories) | 0 known vulnerabilities | **`AUDIT_EXIT=0` (0 advisories)** | PASS |

### Embedded Version Metadata (`target\release\Otto.exe`)
- `ProductName`: `Otto`
- `FileDescription`: `Otto - Lightweight Windows Keyboard and Mouse Automation`
- `FileVersion`: `0.5.0`
- `ProductVersion`: `0.5.0`
- `OriginalFilename`: `Otto.exe`
- `LegalCopyright`: `MIT License`
- Manifest: `assets/otto.manifest` (`PerMonitorV2` DPI awareness with `true/pm` fallback, `asInvoker`, Common Controls v6, Windows 10/11 compatibility GUIDs)

## 2. Cancellation Latency & Interval Jitter (`tests/latency.rs`, Release)

Command: `cargo test --release --test latency -- --nocapture` (`MockInput` + `MonotonicClock`, zero real input).

| Metric | Design Target | Min | Median | Max | Status |
| --- | --- | --- | --- | --- | --- |
| Cancel **request** latency (20 iters, mid-hold `Ctrl+Shift+S`) | `< 10 ms` | `0.001 ms` (`0 µs`) | `0.005 ms` (`5 µs`) | **`0.007 ms` (`7 µs`)** | PASS |
| Cancel **ack** latency | `< 100 ms` | `0.001 ms` (`1 µs`) | `0.009 ms` (`9 µs`) | **`0.029 ms` (`28 µs`)** | PASS |
| Cancel **cleanup** latency | `< 100 ms` | `0.000 ms` (`0 µs`) | `0.001 ms` (`1 µs`) | **`0.022 ms` (`21 µs`)** | PASS |
| Interval jitter overshoot (10 ticks @ `20 ms`, default Windows timer) | Best-effort (no RTOS claim) | `0.694 ms` | `8.349 ms` | `14.671 ms` | Measured |

## 3. Automated Test Suite Summary (v0.5.0)
- `cargo test`: **246 passed, 0 failed** (`242` unit + `2` latency + `1` smoke + `1` 8-hour simulated soak `tests/soak_sim.rs`)
- `cargo test --all-features --test windows_integration -- --ignored` (verified in v0.1.0): **4/4 passed** on live dual-monitor negative-origin desktop (`3840×1138`)

## 4. Release Artifact Checksums (v0.5.0 Local Build)
- `target\release\Otto.exe` (`1,029,632 bytes`): SHA-256 `A33354F9878B9FA2857D5F8910FA4ECC4A13E5C9E50AD5BF0A2E72435673CB3F`
- `dist\Otto-v0.5.0-windows-x64.zip` (`502,432 bytes`): SHA-256 `40DAAD521B9C9B5EA4C96CD49BD02637967ED9D878A7B97C52E96522963B5389`

## 5. Deferred Real-Hardware / Wall-Clock Checks (Post-v0.1.0)
- Real **≥ 8-hour wall-clock Windows soak test**.
- Manual matrix: Windows 10 22H2, mixed DPI (`150%`/`200%`), portrait orientation, non-US keyboard layout, and physical sleep/resume/session-lock.
- Unsigned executable note: Microsoft Defender SmartScreen warnings are expected for unsigned zero-cost releases; do not instruct users to disable security protections.
