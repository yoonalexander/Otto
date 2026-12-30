# Otto v0.3.0 Release Notes

**Otto v0.3.0** focuses on everyday usability, configuration, and polish — keeping Otto a single, fast, offline native Windows executable (`windows = "0.62.2"` only, zero external GUI/async/network crates, zero global hooks, zero telemetry).

## What's New in v0.3.0

### Usability & Configuration
- **Stable Action IDs (`ActionId`):** Every action now carries a persistent unique ID (`"action-1"`, `"action-2"`, …) saved in `config.json` and exported profiles. Reordering preserves IDs, duplicating assigns a new ID, deleting leaves surviving IDs intact, and legacy v1/v2 configs without `"id"` migrate automatically.
- **Searchable Key Picker:** Type directly inside the custom Key dropdown (and Global Hotkeys pickers) to filter all 121 keys instantaneously — case-insensitive substring matching, `Up`/`Down`/`PgUp`/`PgDn`/`Home`/`End`/`Enter` navigation, `Esc` clears query then closes, and zero focus flicker.
- **Custom Dark & Light Right-Click Context Menus:** Replaced stock Win32 popup menus with borderless rounded Antigravity-styled menus (`DWMWCP_ROUNDSMALL`, `DWMWA_TRANSITIONS_FORCEDISABLED`, crimson destructive hover) for the **Actions list** (`Test`, `Enable`/`Disable`, `Duplicate`, `Move up/down`, `Remove`), **Profiles list**, and sidebar **`···`** button.
- **Dedicated Settings Dialog & Persisted `AppSettings`:** New Gear icon button in the top-right title bar opens a unified Settings dialog covering:
  - **Appearance:** `Dark` / `Light` theme (now persisted across restarts!).
  - **Window:** `Minimize / close to system tray` toggle (when disabled, closing exits cleanly and minimizing sends Otto to the taskbar).
  - **Global Hotkeys:** active bindings summary + **`Configure hotkeys…`** quick-open button.
  - **Configuration Storage:** live read-only mode (`Default` vs `Portable`) and active file path.
  - **About:** version, license, and offline privacy summary.

## Backward Compatibility
- All `v0.1.0` and `v0.2.0` `config.json` files and exported profiles load unchanged (`id` migrates deterministically, `settings` defaults to `dark_mode: true`, `minimize_to_tray: true`).

## Important Notes
- **Unsigned executable:** Because Otto is free and zero-cost (no paid code-signing certificate), Microsoft Defender SmartScreen may display an "Unknown publisher" warning. Verify the download source and SHA-256 checksum; do not disable Windows security protections.
- Real ≥ 8-hour wall-clock Windows soak test and Win10 22H2 / mixed-DPI / portrait / non-US layout / sleep-resume-lock hardware checks remain deferred post-v0.1.0.
