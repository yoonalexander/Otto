# Otto v0.5.0 Release Notes

**Otto v0.5.0** adds power-user scheduling, tray ergonomics, system polish, and full-configuration backup & portability — all in a single, offline, native Windows executable under **1 MiB** (`windows = "0.62.2"` only, zero external GUI/async/network crates, zero global hooks, zero telemetry).

## What's New in v0.5.0

### Power Features & Polish
- **Quick Profile Switching from System Tray:** Right-click Otto's tray icon and use the new **`Profiles`** submenu (up to 64 profiles, checkmark on the active profile, safely disabled while running).
- **Custom Weekday Scheduling & Multiple Daily Times:** Schedule mode now supports **`Custom`** weekday masks (e.g., `Mon,Wed,Fri`, `MWF`, `1,3,5`) and comma-separated multiple daily times (e.g., `09:00:00, 12:30:00, 17:00:00`) while keeping full DST and missed-run safety.
- **Keep Computer Awake While Running:** Opt-in toggle in **Settings** (`default: off`). Uses Win32 `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` strictly while `Running`, automatically clearing back to `ES_CONTINUOUS` on `Pause`, `Stop`, `Fault`, setting disable, or `Exit`.
- **On-Screen Floating Running Indicator Pill:** Opt-in click-through, non-activating pill badge (`default: off`) anchored at the top-right of your primary monitor work area showing **`Running · F9 Stop`** (emerald dot) or **`Paused · F9 Stop`** (amber dot) matching your Dark/Light theme. Zero timers, zero idle CPU.
- **Full Configuration Backup & Portability:** New **`Open folder`**, **`Export all…`**, and **`Import all…`** controls in **Settings** (`otto-config-backup.json`, Idle-only import, never auto-starts), plus automatic **3-copy rolling `.bak` backups** (`config.json.bak`, `.bak.1`, `.bak.2`) on save.

## Backward Compatibility
- All `v0.1.0`–`v0.4.0` `config.json` files and exported profiles load unchanged (new `AppSettings` flags default to `false`; `extra_times` omitted when empty).

## Important Notes
- **Unsigned executable:** Because Otto is free and zero-cost (no paid code-signing certificate), Microsoft Defender SmartScreen may display an "Unknown publisher" warning. Verify the download source and SHA-256 checksum; do not disable Windows security protections.
- Real ≥ 8-hour wall-clock Windows soak test and Win10 22H2 / mixed-DPI / portrait / non-US layout / sleep-resume-lock hardware checks remain deferred post-v0.1.0.
