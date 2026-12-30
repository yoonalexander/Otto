# Otto v0.4.0 Release Notes

**Otto v0.4.0** completes Otto's application-aware automation suite — still packaged as a single, fast, offline, native Windows executable under **1 MB** (`windows = "0.62.2"` only, zero external GUI/async/network crates, zero global hooks, zero telemetry).

## What's New in v0.4.0

### Application-Aware Automation
- **Target Window-Close Stop Guard:** New **`Stop if target window closes`** toggle chip in the Target Application dialog. Distinguishes *alt-tabbing away* (handled by `Skip` / `Pause` / `Stop`) from the target application *actually closing* (checked hook-free via read-only `EnumWindows`). When closed, Otto aborts cleanly, releases all held inputs, skips `On completion` triggers, and logs `"Stopped: target window closed."`.
- **Profile-Specific Global Hotkeys:** Assign an optional global hotkey to any profile via **`Profile hotkey…`** (in the Profiles right-click menu or sidebar **`···`** menu). Uses `RegisterHotKey` + `MOD_NOREPEAT` (zero global hooks), validates no collisions with `Toggle` (`F8`), `Emergency Stop` (`F9`), or other profiles, never drops `Emergency Stop` on partial registration failure, and switches profiles safely only when `Idle`.
- **App-Specific Profiles (Persisted Per-Profile Target Rule):** Target Application rules (including `stop_on_close`) now live directly on each `Profile` in `config.json`, swap automatically when switching profiles, carry over on profile duplication, and display compact `· <app>` / `[<hotkey>]` badges on sidebar profile rows.

## Backward Compatibility
- All `v0.1.0`–`v0.3.0` `config.json` files and exported profiles load unchanged (`stop_on_close` defaults to `false`, `hotkey` and `target_rule` default to `None`).

## Important Notes
- **Unsigned executable:** Because Otto is free and zero-cost (no paid code-signing certificate), Microsoft Defender SmartScreen may display an "Unknown publisher" warning. Verify the download source and SHA-256 checksum; do not disable Windows security protections.
- Real ≥ 8-hour wall-clock Windows soak test and Win10 22H2 / mixed-DPI / portrait / non-US layout / sleep-resume-lock hardware checks remain deferred post-v0.1.0.
