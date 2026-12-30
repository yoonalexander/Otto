# Otto v0.2.0 Release Notes

**Otto v0.2.0** expands Otto's automation engine and polishes everyday usability while staying true to its core promise: a single, lightweight, offline, native Windows executable (`windows = "0.62.2"` only, zero external GUI/async/network crates, zero global hooks, zero telemetry).

## What's New in v0.2.0

### Expanded Automation
- **Mouse Drag-and-Drop action (`Mouse Drag`):** Move to start → press button → smooth interruptible interpolated move (`duration_ms` up to `60 s`, `steps` `1..=200`) → release button, with strict `HeldMouseButtons` ownership, mid-drag cancel cleanup, and optional `restore_cursor`.
- **Explicit Key Down / Key Up action modes:** New `Mode` dropdown (`Tap` | `Down` | `Up`) for keyboard actions. Conservative `HeldInputs` tracking avoids double-pressing, treats unmatched `KeyUp` as a safe no-op, and guarantees reverse-order release on Stop, Pause, Cancel, Fault, or Exit.
- **Additional Lifecycle & Elapsed Triggers:**
  - **On start:** runs once when automation begins (right after any start countdown).
  - **On completion:** runs once when automation finishes **naturally** (`Max runs`, `Max dur`, or finite `Sequence` completion) — strictly skipped on manual Stop, Emergency Stop, Cancel, Fault, Sleep, or Session Lock.
  - **After elapsed:** runs once after a configured elapsed run time (`1 ms` to `24 h`).

### UI & Polish
- **Contextual Mode Settings Strip:** Clearly explains and configures all three modes right below the toolbar:
  - **Interval:** `"Each enabled action repeats independently on its own timer."`
  - **Sequence:** exposes `Repeat` (`Infinite` | `Once` | `Count` + `Times`), relabels inspector to `Delay before`, and displays action rows as `delay Xs`.
  - **Schedule:** exposes `Recurrence` (`Daily` | `Weekdays` | `Once`), `Time (HH:MM:SS)`, and `Date (YYYY-MM-DD)` for `Once`.
- **Upgraded Typography:** Switched UI text to **`Segoe UI Variable Text`** (medium/semibold, larger legible sizes, automatic `Segoe UI` fallback on Windows 10) and Activity log to **`Cascadia Mono`** (`Consolas` fallback).
- **Zero-Lag Persistent Dual-DIB Theme Cross-Fade:** Replaced the one-shot overlay with a reusable offscreen SWAR 32bpp cross-fade engine (`DWMWA_TRANSITIONS_FORCEDISABLED`, `DwmFlush`, zero idle RAM, smooth mid-fade reversal when rapidly clicking the Sun/Moon toggle).

## Backward Compatibility
- All `v0.1.0` `config.json` files and exported profiles load unchanged (`key_mode` defaults to `Tap`, `mouse_drag` defaults optional fields cleanly, new trigger variants are opt-in).

## Important Notes
- **Unsigned executable:** Because Otto is free and zero-cost (no paid code-signing certificate), Microsoft Defender SmartScreen may display an "Unknown publisher" warning. Verify the download source and SHA-256 checksum; do not disable Windows security protections.
- Real ≥ 8-hour wall-clock Windows soak test and Win10 22H2 / mixed-DPI / portrait / non-US layout / sleep-resume-lock hardware checks remain deferred post-v0.1.0.
