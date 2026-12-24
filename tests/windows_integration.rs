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
