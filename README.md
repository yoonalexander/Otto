# Otto

Lightweight, offline native Windows utility for automating keyboard and mouse input: auto-clicker, auto-key presser, ordered sequences, and scheduled routines in a single standalone **`Otto.exe`** (`~842 KiB`, zero external GUI/network/async crates).

![Otto Dark Mode](assets/screenshots/otto-dark.png)

<details>
<summary>Light Mode screenshot</summary>

![Otto Light Mode](assets/screenshots/otto-light.png)

</details>

## Features
- **Keyboard & Mouse Automation:** 121 keyboard identities (113 keys including multimedia + 8 left/right modifiers), keyboard chords, left/right/middle/X1/X2 mouse buttons, multi-click, scrolling, cursor movement, fixed/relative positions, runtime `restore_cursor` (skips if you move the mouse), and privacy-safe Unicode text typing (`KEYEVENTF_UNICODE`, never logged).
- **Three Modes:** Drift-free monotonic **Interval**, ordered **Sequence**, and calendar **Scheduled** (`Once` / `Daily` / `Weekdays`, DST & missed-run safe) plus `Before`/`After` action chaining with cycle detection.
- **Safety & Guards:** Customizable global hotkeys (`F8` Start/Pause/Resume, `F9` Emergency Stop via `RegisterHotKey`, zero global hooks), conflict checking, held-input tracking & partial-dispatch cleanup, `SingleInstanceGuard`, hook-free **Target App** focus guard, hook-free **Pixel Color** condition, and sleep/session-lock auto-stop.
- **Modern Native Win32 UI:** Integrated custom title bar with bare GDI+ vector logo, Dark & Light themes with smooth cross-fade transition, collapsible sidebar with drag-and-drop profile reordering, custom scrollable dropdowns, recessed input wells, pill toggle switches, Undo/Redo (`50` steps), live stats bar, and system tray operation.
- **Portable & Resilient Profiles:** Profile CRUD, rename, duplicate, starter templates, import/export, atomic JSON saves with `.bak` crash recovery.

Full feature list: [FEATURES.md](FEATURES.md).

## Principles
Lightweight, simple, reliable, safe, fully offline, zero telemetry, zero accounts, no administrator rights, no paid dependencies. Licensed under [MIT](LICENSE).

## Supported Systems
Windows 10 22H2 and Windows 11 (x64).

## Configuration Storage
- **Default:** `%LOCALAPPDATA%\Otto\config.json`
- **Portable mode:** Create an empty file named `portable.flag` next to `Otto.exe`; configuration is then stored in `config.json` beside the executable.
- Otto never silently switches between default and portable storage. If the chosen directory is unwritable, Otto continues with in-memory settings and warns the user.

## Measured v0.1.0 Release Footprint
| Metric | Measured |
| --- | --- |
| Release `Otto.exe` size | **`862,208 bytes`** (`842.0 KiB`) |
| Cold startup (`MainWindowHandle`) | **`251 ms`** |
| Visible idle RAM (`WorkingSet64`) | **`16.84 MB`** |
| Max cancel latency (request / ack / cleanup) | **`21 µs` / `167 µs` / `20 µs`** |
| `cargo audit` (16 deps) | **0 vulnerabilities** |

See [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for full details and methodology.

## Building from Source
Requires Rust stable (`x86_64-pc-windows-msvc`) and Visual Studio 2022 Build Tools (`rc.exe` / `link.exe`):
```powershell
cargo build --release --locked
```
Output: `target\release\Otto.exe`.

Standard verification suite:
```powershell
.\scripts\check.ps1
```
Default test commands (`cargo test`, `cargo test --all-features`) **never** generate real keyboard or mouse input.

## Known Limitations
- Windows blocks synthetic input into elevated windows (unless Otto is also elevated), the lock screen / UAC secure desktop, and apps that reject injected input. Otto does not attempt to bypass these boundaries.
- A successful `SendInput` call means Windows accepted the events, not that the target application processed them.
- `Otto.exe` is unsigned (no paid code-signing certificate), so Microsoft Defender SmartScreen may warn on first run. Verify the download source and SHA-256 checksum; do not disable Windows protections.
- Abrupt process termination (`TerminateProcess`, power loss, OS crash) cannot run application-level held-input cleanup.

## Documentation
- [FEATURES.md](FEATURES.md) – detailed user feature inventory
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md) – measured release benchmarks & audit
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) – architecture, cancellation & safety contracts
- [docs/TESTING.md](docs/TESTING.md) – testing strategy & isolation rules
- [docs/DESIGN.md](docs/DESIGN.md) – product & technical design specification
- [ROADMAP.md](ROADMAP.md) – implementation status
- [AGENTS.md](AGENTS.md) – contributor & AI agent conventions
