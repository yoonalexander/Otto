# Otto v0.4.0 — Measured Release Benchmarks & Audit

All numbers below were measured directly on this Windows machine against the release build of **Otto v0.4.0** (local, awaiting approval to commit/push/tag/publish). No numbers are estimated or extrapolated.

## 1. Binary, Startup & Idle Footprint

| Metric | Design Target | Measured (v0.4.0 Release) | Status |
| --- | --- | --- | --- |
| Release executable (`target\release\Otto.exe`) | `< 10 MB` (pref `<= 8 MB`) | **`989,184 bytes`** (`966.0 KiB` / `0.94 MiB`) | PASS |
| Cold startup to `MainWindowHandle` | `< 1 s` | **`136 ms`** | PASS |
| Visible idle working set (`WorkingSet64`) | `< 30 MB` | **`19.56 MB`** (`20,512,768 bytes`) | PASS |
| External crates | Minimal, no GUI/async/net | **`windows = "0.62.2"` only** (`16` transitive crates) | PASS |
| `cargo audit` (`0.23.0`, 1,711 advisories) | 0 known vulnerabilities | **`AUDIT_EXIT=0` (0 advisories)** | PASS |

### Embedded Version Metadata (`target\release\Otto.exe`)
- `ProductName`: `Otto`
- `FileDescription`: `Otto - Lightweight Windows Keyboard and Mouse Automation`
- `FileVersion`: `0.4.0`
- `ProductVersion`: `0.4.0`
- `OriginalFilename`: `Otto.exe`
- `LegalCopyright`: `MIT License`
- Manifest: `assets/otto.manifest` (`PerMonitorV2` DPI awareness with `true/pm` fallback, `asInvoker`, Common Controls v6, Windows 10/11 compatibility GUIDs)

## 2. Cancellation Latency & Interval Jitter (`tests/latency.rs`, Release)

Command: `cargo test --release --test latency -- --nocapture` (`MockInput` + `MonotonicClock`, zero real input).

| Metric | Design Target | Min | Median | Max | Status |
| --- | --- | --- | --- | --- | --- |
| Cancel **request** latency (20 iters, mid-hold `Ctrl+Shift+S`) | `< 10 ms` | `0.001 ms` (`0 µs`) | `0.006 ms` (`5 µs`) | **`0.007 ms` (`7 µs`)** | PASS |
| Cancel **ack** latency | `< 100 ms` | `0.001 ms` (`0 µs`) | `0.010 ms` (`9 µs`) | **`0.031 ms` (`30 µs`)** | PASS |
| Cancel **cleanup** latency | `< 100 ms` | `0.000 ms` (`0 µs`) | `0.001 ms` (`1 µs`) | **`0.015 ms` (`15 µs`)** | PASS |
| Interval jitter overshoot (10 ticks @ `20 ms`, default Windows timer) | Best-effort (no RTOS claim) | `2.550 ms` | `9.161 ms` | `15.215 ms` | Measured |

## 3. Automated Test Suite Summary (v0.4.0)
- `cargo test`: **239 passed, 0 failed** (`235` unit + `2` latency + `1` smoke + `1` 8-hour simulated soak `tests/soak_sim.rs`)
- `cargo test --all-features --test windows_integration -- --ignored` (verified in v0.1.0): **4/4 passed** on live dual-monitor negative-origin desktop (`3840×1138`)

## 4. Release Artifact Checksums (v0.4.0 Local Build)
- `target\release\Otto.exe` (`989,184 bytes`): SHA-256 `EB916A339E31FA1811B88BC1D78EA0D51124E8D62D0055330D1A6A832446AE00`
- `dist\Otto-v0.4.0-windows-x64.zip` (`485,811 bytes`): SHA-256 `2428919DDE544D98999BA3D52E5EDBF506707F2AEE832C92E89EA82408C6FB7C`

## 5. Deferred Real-Hardware / Wall-Clock Checks (Post-v0.1.0)
- Real **≥ 8-hour wall-clock Windows soak test**.
- Manual matrix: Windows 10 22H2, mixed DPI (`150%`/`200%`), portrait orientation, non-US keyboard layout, and physical sleep/resume/session-lock.
- Unsigned executable note: Microsoft Defender SmartScreen warnings are expected for unsigned zero-cost releases; do not instruct users to disable security protections.
