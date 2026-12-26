<p align="center">
  <a href="https://github.com/yoonalexander/Otto/releases/latest">
    <img src="./assets/otto-app-icon-compact.png" width="80" height="80" alt="Otto logo" />
  </a>
</p>

<h1 align="center">Otto</h1>

<p align="center">Lightweight, offline keyboard and mouse automation for Windows.</p>

<p align="center">
  <a href="https://github.com/yoonalexander/Otto/releases/latest"><strong>Download</strong></a> ·
  <a href="./FEATURES.md">Features</a> ·
  <a href="./docs/BENCHMARKS.md">Benchmarks</a> ·
  <a href="./docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="./ROADMAP.md">Roadmap</a> ·
  <a href="https://github.com/yoonalexander/Otto/issues">Issues</a>
</p>

<p align="center">
  <a href="https://github.com/yoonalexander/Otto/releases/latest">
    <img src="./assets/screenshots/otto-dark-hero.png" width="100%" alt="Otto running on Windows in dark mode with profiles, actions, editor, and activity log" />
  </a>
</p>

Otto automates repetitive keyboard presses, shortcuts, mouse clicks, scrolls, and timed sequences without scripting. Configure an action in seconds, leave it running quietly in your system tray, and stop it instantly with a global hotkey.

It ships as a single standalone **`Otto.exe`** (`842 KiB`) built in Rust on native Win32—no runtime installer, no browser engine, no internet connection, and no administrator rights.

## What you get

- **Keyboard and mouse in one place.** 121 keyboard identities (including multimedia keys and left/right modifiers), chords, mouse buttons (Left, Right, Middle, X1, X2), multi-click, scrolling, cursor moves, fixed or relative coordinates, and privacy-safe Unicode text typing (never logged).
- **Three automation modes.** Drift-free monotonic **Interval**, ordered **Sequence**, and calendar **Scheduled** (`Once`, `Daily`, `Weekdays`, DST and missed-run safe), plus `Before`/`After` action chaining with cycle detection.
- **Built for safety.** Customizable global hotkeys (`F8` Start/Pause/Resume, `F9` Emergency Stop via `RegisterHotKey`—no global hooks), held-input tracking and partial-dispatch cleanup, runtime `restore_cursor`, single-instance protection, and auto-stop on sleep or session lock.
- **Smart guards.** Hook-free **Target App** focus guard, window-relative coordinates, and **Pixel Color** conditions so actions only fire when you want them to.
- **Portable and resilient.** Profiles with rename, duplicate, drag-and-drop reordering, starter templates, import/export, Undo/Redo, and atomic JSON saves with `.bak` recovery.
- **Actually lightweight.** `842 KiB` executable, `251 ms` cold start, `16.84 MB` idle RAM, `21 µs` max cancel request latency. We measure it and treat bloat as a bug.
- **Local and open.** Zero telemetry, zero accounts, zero network crates. Source code is MIT licensed.

<details>
<summary>Light mode screenshot</summary>

<p align="center">
  <img src="./assets/screenshots/otto-light-hero.png" width="100%" alt="Otto running on Windows in light mode" />
</p>

</details>

## Install

### Download

Grab the latest standalone `Otto.exe` or portable ZIP from [Releases](https://github.com/yoonalexander/Otto/releases/latest) (Windows 10 22H2 / Windows 11, x64).

- **Default config:** `%LOCALAPPDATA%\Otto\config.json`
- **Portable mode:** Create an empty file named `portable.flag` next to `Otto.exe`, and Otto stores `config.json` beside the executable instead. Otto never silently switches between modes.

### Build from source

Requires Rust stable (`x86_64-pc-windows-msvc`) and Visual Studio 2022 Build Tools (`rc.exe` / `link.exe`):

```powershell
cargo build --release --locked
```

Output: `target\release\Otto.exe`.

Run the verification suite (default tests never generate real keyboard or mouse input):

```powershell
.\scripts\check.ps1
```

## "Wait, what are you selling me?"

Nothing. Simple auto-clickers are too limited, full scripting frameworks like AutoHotkey make you maintain scripts for everyday tasks, and Electron apps burn hundreds of megabytes just to press a key every ten seconds.

Otto is built to do one job reliably: fast, local, predictable desktop automation in a tiny native Windows binary you can trust and understand.

## Performance

Measured on the v0.1.0 release build (`windows = "0.62.2"` only, zero third-party GUI/async/network crates):

| Metric | Measured |
| --- | --- |
| Release `Otto.exe` | `862,208 bytes` (`842.0 KiB`) |
| Cold startup (`MainWindowHandle`) | `251 ms` |
| Idle working set (`WorkingSet64`) | `16.84 MB` |
| Max cancel latency (request / ack / cleanup) | `21 µs` / `167 µs` / `20 µs` |
| `cargo audit` (16 deps) | `0` vulnerabilities |

Full methodology and integration results live in [docs/BENCHMARKS.md](./docs/BENCHMARKS.md).

## Documentation

- [Features](./FEATURES.md)
- [Benchmarks & audit](./docs/BENCHMARKS.md)
- [Architecture & safety contracts](./docs/ARCHITECTURE.md)
- [Testing strategy](./docs/TESTING.md)
- [Design specification](./docs/DESIGN.md)
- [Roadmap](./ROADMAP.md)
- [Release notes (v0.1.0)](./docs/RELEASE_NOTES_v0.1.0.md)

## Known limitations

- Windows blocks synthetic input into elevated windows (unless Otto is also elevated), the lock screen / UAC secure desktop, and apps that reject injected input. Otto does not attempt to bypass these boundaries.
- A successful `SendInput` call means Windows accepted the events, not that the target application processed them.
- `Otto.exe` is unsigned (no paid code-signing certificate), so Microsoft Defender SmartScreen may warn on first launch. Verify the download source and published SHA-256 checksum; do not disable Windows protections.
- Abrupt process termination (`TerminateProcess`, power loss, OS crash) cannot run application-level held-input cleanup.

## Contributing

Read [AGENTS.md](./AGENTS.md) before opening a pull request. Small, focused fixes are the easiest to review and merge.

## License

The source code in this repository is licensed under the [MIT License](./LICENSE).
