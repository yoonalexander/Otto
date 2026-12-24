//! Feature-gated Win32 integration tests that may generate REAL keyboard input.
//!
//! Every test in this file MUST be marked `#[ignore]` and invoked explicitly:
//! `cargo test --features windows-integration --test windows_integration -- --ignored --nocapture`

#![cfg(feature = "windows-integration")]

use otto::input::event::{InputEvent, KeyboardInput};
use otto::input::key::Key;
use otto::input::sink::InputSink;
use otto::input::win::WinKeyboardSink;

#[test]
#[ignore = "Generates real keyboard input (F24 key down/up); run explicitly in a controlled environment."]
fn real_send_input_f24_tap() {
    eprintln!(
        "WARNING: About to send real keyboard input (F24 down + F24 up) via Win32 SendInput. \
         Ensure focus is in a safe, controlled test window."
    );
    let mut sink = WinKeyboardSink::new();
    let events = [
        InputEvent::KeyDown(KeyboardInput::Key(Key::F24)),
        InputEvent::KeyUp(KeyboardInput::Key(Key::F24)),
    ];
    sink.dispatch(&events)
        .expect("Win32 SendInput should accept F24 down/up in an unrestricted session");
}

#[test]
#[ignore = "Queries live Win32 cursor and virtual-desktop bounds; run explicitly in an interactive desktop session."]
fn real_mouse_query_cursor_and_bounds() {
    eprintln!(
        "WARNING: About to query live Win32 cursor position and virtual-desktop bounds \
         (no synthetic mouse clicks are sent by this test)."
    );
    let bounds = otto::input::win::mouse::query_virtual_desktop_bounds()
        .expect("GetSystemMetrics should return positive virtual-desktop dimensions");
    let pos = otto::input::win::mouse::query_cursor_pos()
        .expect("GetCursorPos should succeed in an interactive desktop session");
    eprintln!("virtual desktop bounds: {bounds:?}, cursor pos: {pos:?}");
}

#[test]
#[ignore = "Queries live Win32 monitor topology; run explicitly in an interactive desktop session."]
fn real_display_enumerate_monitors() {
    use otto::display::DisplayProvider;
    eprintln!(
        "WARNING: About to enumerate live Win32 displays via EnumDisplayMonitors \
         (read-only query; no synthetic input is sent)."
    );
    let monitors = otto::display::win::WinDisplayProvider::new()
        .monitors()
        .expect("EnumDisplayMonitors should return at least one monitor");
    eprintln!("enumerated {} monitor(s): {monitors:#?}", monitors.len());
}

#[test]
#[ignore = "Registers a temporary global hotkey (Ctrl+Alt+Shift+F24) and immediately unregisters it."]
fn real_hotkey_register_and_shutdown() {
    use otto::hotkeys::conflict::{ControlHotkeyRole, HotkeyBinding, HotkeyModifiers};
    use otto::hotkeys::win::HotkeyThreadHandle;
    use std::sync::mpsc;

    eprintln!(
        "WARNING: About to register temporary global hotkey Ctrl+Alt+Shift+F24 via \
         Win32 RegisterHotKey and immediately unregister it."
    );
    let binding = HotkeyBinding {
        role: ControlHotkeyRole::EmergencyStop,
        key: Key::F24,
        modifiers: HotkeyModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: false,
        },
    };
    let (tx, _rx) = mpsc::channel();
    let handle = HotkeyThreadHandle::spawn(vec![binding], tx)
        .expect("RegisterHotKey for Ctrl+Alt+Shift+F24 should succeed");
    handle.shutdown();
}
