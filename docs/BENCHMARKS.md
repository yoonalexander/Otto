# Otto v0.2.0 — Measured Release Benchmarks & Audit

All numbers below were measured directly on this Windows machine against the release build of **Otto v0.2.0** (local, awaiting approval to push/tag/publish). No numbers are estimated or extrapolated.

## 1. Binary, Startup & Idle Footprint

| Metric | Design Target | Measured (v0.2.0 Release) | Status |
| --- | --- | --- | --- |
| Release executable (`target\release\Otto.exe`) | `< 10 MB` (pref `<= 8 MB`) | **`921,600 bytes`** (`900.0 KiB` / `0.88 MiB`) | PASS |
| Cold startup to `MainWindowHandle` | `< 1 s` | **`239 ms`** | PASS |
| Visible idle working set (`WorkingSet64`) | `< 30 MB` | **`19.38 MB`** (`20,324,352 bytes`) | PASS |
| External crates | Minimal, no GUI/async/net | **`windows = "0.62.2"` only** (`16` transitive crates) | PASS |
| `cargo audit` (`0.23.0`, 1,711 advisories) | 0 known vulnerabilities | **`AUDIT_EXIT=0` (0 advisories)** | PASS |

### Embedded Version Metadata (`target\release\Otto.exe`)
- `ProductName`: `Otto`
- `FileDescription`: `Otto - Lightweight Windows Keyboard and Mouse Automation`
- `FileVersion`: `0.2.0`
- `ProductVersion`: `0.2.0`
- `OriginalFilename`: `Otto.exe`
- `LegalCopyright`: `MIT License`
- Manifest: `assets/otto.manifest` (`PerMonitorV2` DPI awareness with `true/pm` fallback, `asInvoker`, Common Controls v6, Windows 10/11 compatibility GUIDs)

## 2. Cancellation Latency & Interval Jitter (`tests/latency.rs`, Release)

Command: `cargo test --release --test latency -- --nocapture` (`MockInput` + `MonotonicClock`, zero real input).

| Metric | Design Target | Min | Median | Max | Status |
| --- | --- | --- | --- | --- | --- |
| Cancel **request** latency (20 iters, mid-hold `Ctrl+Shift+S`) | `< 10 ms` | `0.002 ms` (`2 µs`) | `0.009 ms` (`8 µs`) | **`0.020 ms` (`20 µs`)** | PASS |
| Cancel **ack** latency | `< 100 ms` | `0.003 ms` (`3 µs`) | `0.024 ms` (`24 µs`) | **`0.041 ms` (`41 µs`)** | PASS |
| Cancel **cleanup** latency | `< 100 ms` | `0.000 ms` (`0 µs`) | `0.001 ms` (`1 µs`) | **`0.036 ms` (`36 µs`)** | PASS |
| Interval jitter overshoot (10 ticks @ `20 ms`, default Windows timer) | Best-effort (no RTOS claim) | `0.643 ms` | `8.241 ms` | `14.587 ms` | Measured |

## 3. Automated Test Suite Summary (v0.2.0)
- `cargo test`: **227 passed, 0 failed** (`223` unit + `2` latency + `1` smoke + `1` 8-hour simulated soak `tests/soak_sim.rs`)
- `cargo test --all-features --test windows_integration -- --ignored` (verified in v0.1.0): **4/4 passed** on live dual-monitor negative-origin desktop (`3840×1138`)

## 4. Release Artifact Checksums (v0.2.0 Local Build)
- `target\release\Otto.exe` (`921,600 bytes`): SHA-256 `2539394659801CC4C4FB6576F0D740B397175D8E554A58131B18CFFEF05BC9D0`
- `dist\Otto-v0.2.0-windows-x64.zip` (`456,130 bytes`): SHA-256 `D73E16C5085519B1D8F234139BF52EC42CAACC274A8629F3A1A6A84BB733A550`

## 5. Deferred Real-Hardware / Wall-Clock Checks (Post-v0.1.0)
- Real **≥ 8-hour wall-clock Windows soak test**.
- Manual matrix: Windows 10 22H2, mixed DPI (`150%`/`200%`), portrait orientation, non-US keyboard layout, and physical sleep/resume/session-lock.
- Unsigned executable note: Microsoft Defender SmartScreen warnings are expected for unsigned zero-cost releases; do not instruct users to disable security protections.
