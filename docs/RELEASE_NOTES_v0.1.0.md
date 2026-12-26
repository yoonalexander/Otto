# Otto v0.1.0 Release Notes

**Otto v0.1.0** is the initial public release of Otto — a lightweight, offline, native Windows desktop keyboard and mouse automation utility built in Rust with zero external GUI, async, or network dependencies (`windows = "0.62.2"` only).

## Highlights
- **Standalone executable:** Single `Otto.exe` (`862,208 bytes` / `842.0 KiB`), no runtime installer, no internet connection, no telemetry, no admin rights required (`asInvoker`).
- **Keyboard & Mouse Automation:** 121 keyboard identities (including multimedia keys and left/right modifiers), keyboard chords, mouse clicks (Left/Right/Middle/X1/X2), multi-click, scrolling, cursor movement, fixed/relative coordinates, runtime `restore_cursor` (won't yank if you move the mouse), and privacy-safe Unicode text typing (`KEYEVENTF_UNICODE`, never logged).
- **Modes & Scheduling:** Drift-free monotonic **Interval**, ordered **Sequence**, calendar **Scheduled** (`Once` / `Daily` / `Weekdays`, DST & missed-run safe), execution limits/countdown/immediate-first, and `Before`/`After` action chaining with cycle detection.
- **Safety & Guards:** Customizable global control hotkeys (`F8` Start/Pause/Resume, `F9` Emergency Stop via `RegisterHotKey`, zero global hooks), conflict checking, held-input cleanup, single-instance protection, hook-free **Target App** focus guard, hook-free **Pixel Color** condition, and automatic stop on sleep/session lock.
- **Modern Native Win32 UI:** Antigravity-inspired monochromatic flat workspace with integrated custom title bar, bare GDI+ vector logo, Dark & Light themes with 180 ms cross-fade animation, collapsible sidebar with drag-and-drop profile reordering, custom scrollable dropdowns, recessed input wells, pill toggle switches, Undo/Redo, and restyled modal dialogs.
- **Portable Mode:** Drop an empty `portable.flag` file beside `Otto.exe` to store `config.json` next to the executable instead of `%LOCALAPPDATA%\Otto\`.

## Verification & Benchmarks (Measured)
- **Release binary:** `862,208 bytes` (`842.0 KiB`), Per-Monitor V2 DPI manifest, embedded `0.1.0` `VS_VERSION_INFO` and compact icon.
- **Cold startup:** `251 ms` to `MainWindowHandle`.
- **Visible idle RAM:** `16.84 MB` (`WorkingSet64`).
- **Cancellation latency (`tests/latency.rs`, release):** max request `21 µs`, max ack `167 µs`, max cleanup `20 µs`.
- **Dependency audit (`cargo audit 0.23.0`):** `0` vulnerabilities across 16 dependencies (1,691 advisories scanned).
- **Windows integration tests (`tests/windows_integration.rs`):** 4/4 passed (`real_display_enumerate_monitors`, `real_mouse_query_cursor_and_bounds`, `real_hotkey_register_and_shutdown`, `real_send_input_f24_tap`).
- **Headless 8-hour simulated soak (`tests/soak_sim.rs`):** 28,800 ticks, zero drift, bounded `ActivityLog`, zero leaked held inputs.

## Important Notes
- **Unsigned executable:** Because Otto is free and zero-cost (no paid code-signing certificate), Microsoft Defender SmartScreen may display an "Unknown publisher" warning. Verify the source repository and published SHA-256 checksum; do not disable Windows security protections.
- **Manual tests still recommended before heavy production use:** real 8-hour wall-clock Windows soak test, Windows 10 22H2 check, mixed-DPI (`150%`/`200%`), portrait monitor orientation, non-US keyboard layout, and physical sleep/resume/session-lock verification.
