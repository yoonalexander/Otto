# Requirements

Status: **planned** (Phase 0, implemented as documentation, awaiting final review).

## 1. Project decisions
- License MIT. Windows 10 22H2 and Windows 11 only. No administrator privileges for normal operation. No paid dependencies, services or infrastructure. Offline, no telemetry, no account.
- Stack: Rust, egui/eframe (provisional, gated by ARCHITECTURE.md §8), `windows` crate, `SendInput`, `RegisterHotKey`, Win32 monitor APIs, serde/JSON, `tray-icon`. No async runtime, database, embedded browser.
- Config: `%LOCALAPPDATA%\Otto`; explicit portable mode via `portable.flag` next to `Otto.exe`; no silent location switching (ARCHITECTURE.md §2).

## 2. Stack evaluation (summary)
| Choice | Verdict | Trade-offs |
|---|---|---|
| Rust | Keep | Native, no runtime, small binaries. |
| egui/eframe | Keep provisionally | Compact and quick to build, but redraw cost, ~MBs of binary, limited accessibility. Gate and fallbacks in ARCHITECTURE.md §8. |
| `windows` crate | Keep | Official, typed, feature-gated; preferred over `winapi`. |
| `SendInput` | Keep | Sanctioned API; subject to UIPI; events flagged injected. |
| `RegisterHotKey` | Keep | No hooks, no keylogging; limitations in ARCHITECTURE.md §6. |
| Win32 monitor APIs | Keep | Per-monitor-v2 DPI via manifest. |
| `tray-icon` | Keep provisionally | Loop integration checked in P3-0; fallback `Shell_NotifyIconW`. |

## 3. Functional requirements
Keyboard (KB), mouse (MS), position picker (PK), execution modes interval/sequence/scheduled (EX), global hotkeys (HK), profiles (PR), tray (TR), log (LG), as listed in the project brief. Each roadmap package cites acceptance criteria that cover them.

### Defined behaviors
- **Interval:** deadline grid (previous deadline + interval); ticks missed by ≥1 interval are skipped with a logged warning, never replayed in a burst. Ties ordered by (deadline, list index); one serialized dispatcher.
- **Sleep / session lock:** run pauses, held inputs released, intervals re-based on resume; no automatic resume.
- **Scheduled:** local wall-clock. Missed start (app closed/asleep) is not run retroactively and is logged as missed; if still inside the start–end window on wake, it runs for the remainder. DST: a nonexistent local time runs at the next valid instant; an ambiguous time runs once (first occurrence). `WM_TIMECHANGE` re-evaluates the calendar schedule; relative intervals use the monotonic clock and are unaffected.
- **Display loss:** affected actions are flagged and the run pauses with an actionable message; never redirected to another monitor.
- **No automatic resume** after restart or unexpected shutdown.
- **Log:** ring buffer, 1000 entries by default, memory only; "dispatched" (Windows accepted the input) is never presented as "processed by the target".
- **Cancellation, input cleanup, hotkey safety:** ARCHITECTURE.md §4–§6.

## 4. Non-functional targets (engineering targets, measured not promised)
Exe < 10 MB; idle RAM < 30 MB; idle CPU ≈ 0%; cold start < 1 s; e-stop acknowledgment < 100 ms (definitions in ARCHITECTURE.md §4); no network; no admin. Results recorded only after measurement.

## 5. Phase 0 acceptance criteria
- [x] Environment inspected; stack evaluated.
- [x] Architecture, requirements, testing, roadmap, license documented and mutually consistent (review pass performed in P0-R1).
- [ ] Final review/approval by the technical lead.
