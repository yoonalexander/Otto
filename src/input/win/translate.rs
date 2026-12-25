#![forbid(unsafe_code)]
//! Pure, safe translation from Otto's logical keyboard model to Win32 `SendInput` data.
//!
//! Maps all 115 `KeyboardInput` identities (107 `Key` + 8 `Modifier`) exhaustively with
//! no wildcard match arms, preserving left/right modifiers and numpad vs top-row keys.
//!
//! # Layout limitation
//! Punctuation/OEM keys (`Semicolon`, `Equals`, `Comma`, `Minus`, `Period`, `Slash`,
//! `Backquote`, `LeftBracket`, `Backslash`, `RightBracket`, `Quote`) are mapped to the
//! standard US-layout `VK_OEM_*` virtual-key codes; the character produced depends on the
//! active Windows keyboard layout. Scan codes are left at `0` (virtual-key injection).

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_0, VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8, VK_9, VK_A,
    VK_ADD, VK_B, VK_BACK, VK_C, VK_CAPITAL, VK_CONTROL, VK_D, VK_DECIMAL, VK_DELETE, VK_DIVIDE,
    VK_DOWN, VK_E, VK_END, VK_ESCAPE, VK_F, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8,
    VK_F9, VK_F10, VK_F11, VK_F12, VK_F13, VK_F14, VK_F15, VK_F16, VK_F17, VK_F18, VK_F19, VK_F20,
    VK_F21, VK_F22, VK_F23, VK_F24, VK_G, VK_H, VK_HOME, VK_I, VK_INSERT, VK_J, VK_K, VK_L,
    VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_M, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MENU, VK_MULTIPLY, VK_N, VK_NEXT, VK_NUMLOCK,
    VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7,
    VK_NUMPAD8, VK_NUMPAD9, VK_O, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6,
    VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_P, VK_PAUSE, VK_PRIOR,
    VK_Q, VK_R, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SCROLL,
    VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_T, VK_TAB, VK_U, VK_UP, VK_V, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP, VK_W, VK_X, VK_Y, VK_Z,
};

use crate::input::event::{InputEvent, KeyboardInput};
use crate::input::key::{Key, Modifier};

/// Win32 virtual-key code and extended-key flag for a single logical input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinKeySpec {
    pub vk: VIRTUAL_KEY,
    pub extended: bool,
}

impl WinKeySpec {
    const fn standard(vk: VIRTUAL_KEY) -> Self {
        Self {
            vk,
            extended: false,
        }
    }

    const fn extended(vk: VIRTUAL_KEY) -> Self {
        Self { vk, extended: true }
    }
}

/// Translates any [`KeyboardInput`] to its Win32 virtual-key specification.
pub const fn translate_input(input: KeyboardInput) -> WinKeySpec {
    match input {
        KeyboardInput::Key(k) => translate_key(k),
        KeyboardInput::Modifier(m) => translate_modifier(m),
    }
}

/// Exhaustively translates all 107 [`Key`] variants to Win32 virtual-key specs.
pub const fn translate_key(key: Key) -> WinKeySpec {
    match key {
        // Letters
        Key::A => WinKeySpec::standard(VK_A),
        Key::B => WinKeySpec::standard(VK_B),
        Key::C => WinKeySpec::standard(VK_C),
        Key::D => WinKeySpec::standard(VK_D),
        Key::E => WinKeySpec::standard(VK_E),
        Key::F => WinKeySpec::standard(VK_F),
        Key::G => WinKeySpec::standard(VK_G),
        Key::H => WinKeySpec::standard(VK_H),
        Key::I => WinKeySpec::standard(VK_I),
        Key::J => WinKeySpec::standard(VK_J),
        Key::K => WinKeySpec::standard(VK_K),
        Key::L => WinKeySpec::standard(VK_L),
        Key::M => WinKeySpec::standard(VK_M),
        Key::N => WinKeySpec::standard(VK_N),
        Key::O => WinKeySpec::standard(VK_O),
        Key::P => WinKeySpec::standard(VK_P),
        Key::Q => WinKeySpec::standard(VK_Q),
        Key::R => WinKeySpec::standard(VK_R),
        Key::S => WinKeySpec::standard(VK_S),
        Key::T => WinKeySpec::standard(VK_T),
        Key::U => WinKeySpec::standard(VK_U),
        Key::V => WinKeySpec::standard(VK_V),
        Key::W => WinKeySpec::standard(VK_W),
        Key::X => WinKeySpec::standard(VK_X),
        Key::Y => WinKeySpec::standard(VK_Y),
        Key::Z => WinKeySpec::standard(VK_Z),
        // Top-row digits
        Key::Digit0 => WinKeySpec::standard(VK_0),
        Key::Digit1 => WinKeySpec::standard(VK_1),
        Key::Digit2 => WinKeySpec::standard(VK_2),
        Key::Digit3 => WinKeySpec::standard(VK_3),
        Key::Digit4 => WinKeySpec::standard(VK_4),
        Key::Digit5 => WinKeySpec::standard(VK_5),
        Key::Digit6 => WinKeySpec::standard(VK_6),
        Key::Digit7 => WinKeySpec::standard(VK_7),
        Key::Digit8 => WinKeySpec::standard(VK_8),
        Key::Digit9 => WinKeySpec::standard(VK_9),
        // Function keys
        Key::F1 => WinKeySpec::standard(VK_F1),
        Key::F2 => WinKeySpec::standard(VK_F2),
        Key::F3 => WinKeySpec::standard(VK_F3),
        Key::F4 => WinKeySpec::standard(VK_F4),
        Key::F5 => WinKeySpec::standard(VK_F5),
        Key::F6 => WinKeySpec::standard(VK_F6),
        Key::F7 => WinKeySpec::standard(VK_F7),
        Key::F8 => WinKeySpec::standard(VK_F8),
        Key::F9 => WinKeySpec::standard(VK_F9),
        Key::F10 => WinKeySpec::standard(VK_F10),
        Key::F11 => WinKeySpec::standard(VK_F11),
        Key::F12 => WinKeySpec::standard(VK_F12),
        Key::F13 => WinKeySpec::standard(VK_F13),
        Key::F14 => WinKeySpec::standard(VK_F14),
        Key::F15 => WinKeySpec::standard(VK_F15),
        Key::F16 => WinKeySpec::standard(VK_F16),
        Key::F17 => WinKeySpec::standard(VK_F17),
        Key::F18 => WinKeySpec::standard(VK_F18),
        Key::F19 => WinKeySpec::standard(VK_F19),
        Key::F20 => WinKeySpec::standard(VK_F20),
        Key::F21 => WinKeySpec::standard(VK_F21),
        Key::F22 => WinKeySpec::standard(VK_F22),
        Key::F23 => WinKeySpec::standard(VK_F23),
        Key::F24 => WinKeySpec::standard(VK_F24),
        // Navigation and editing
        Key::ArrowUp => WinKeySpec::extended(VK_UP),
        Key::ArrowDown => WinKeySpec::extended(VK_DOWN),
        Key::ArrowLeft => WinKeySpec::extended(VK_LEFT),
        Key::ArrowRight => WinKeySpec::extended(VK_RIGHT),
        Key::Home => WinKeySpec::extended(VK_HOME),
        Key::End => WinKeySpec::extended(VK_END),
        Key::PageUp => WinKeySpec::extended(VK_PRIOR),
        Key::PageDown => WinKeySpec::extended(VK_NEXT),
        Key::Insert => WinKeySpec::extended(VK_INSERT),
        Key::Delete => WinKeySpec::extended(VK_DELETE),
        Key::Backspace => WinKeySpec::standard(VK_BACK),
        Key::Enter => WinKeySpec::standard(VK_RETURN),
        Key::Tab => WinKeySpec::standard(VK_TAB),
        Key::Escape => WinKeySpec::standard(VK_ESCAPE),
        Key::Space => WinKeySpec::standard(VK_SPACE),
        // System and lock keys
        Key::PrintScreen => WinKeySpec::extended(VK_SNAPSHOT),
        Key::ScrollLock => WinKeySpec::standard(VK_SCROLL),
        Key::PauseBreak => WinKeySpec::standard(VK_PAUSE),
        Key::CapsLock => WinKeySpec::standard(VK_CAPITAL),
        Key::NumLock => WinKeySpec::extended(VK_NUMLOCK),
        // Numpad
        Key::Numpad0 => WinKeySpec::standard(VK_NUMPAD0),
        Key::Numpad1 => WinKeySpec::standard(VK_NUMPAD1),
        Key::Numpad2 => WinKeySpec::standard(VK_NUMPAD2),
        Key::Numpad3 => WinKeySpec::standard(VK_NUMPAD3),
        Key::Numpad4 => WinKeySpec::standard(VK_NUMPAD4),
        Key::Numpad5 => WinKeySpec::standard(VK_NUMPAD5),
        Key::Numpad6 => WinKeySpec::standard(VK_NUMPAD6),
        Key::Numpad7 => WinKeySpec::standard(VK_NUMPAD7),
        Key::Numpad8 => WinKeySpec::standard(VK_NUMPAD8),
        Key::Numpad9 => WinKeySpec::standard(VK_NUMPAD9),
        Key::NumpadAdd => WinKeySpec::standard(VK_ADD),
        Key::NumpadSubtract => WinKeySpec::standard(VK_SUBTRACT),
        Key::NumpadMultiply => WinKeySpec::standard(VK_MULTIPLY),
        Key::NumpadDivide => WinKeySpec::extended(VK_DIVIDE),
        Key::NumpadDecimal => WinKeySpec::standard(VK_DECIMAL),
        Key::NumpadEnter => WinKeySpec::extended(VK_RETURN),
        // Punctuation / OEM keys (US-layout role)
        Key::Semicolon => WinKeySpec::standard(VK_OEM_1),
        Key::Equals => WinKeySpec::standard(VK_OEM_PLUS),
        Key::Comma => WinKeySpec::standard(VK_OEM_COMMA),
        Key::Minus => WinKeySpec::standard(VK_OEM_MINUS),
        Key::Period => WinKeySpec::standard(VK_OEM_PERIOD),
        Key::Slash => WinKeySpec::standard(VK_OEM_2),
        Key::Backquote => WinKeySpec::standard(VK_OEM_3),
        Key::LeftBracket => WinKeySpec::standard(VK_OEM_4),
        Key::Backslash => WinKeySpec::standard(VK_OEM_5),
        Key::RightBracket => WinKeySpec::standard(VK_OEM_6),
        Key::Quote => WinKeySpec::standard(VK_OEM_7),
        // Multimedia keys
        Key::VolumeMute => WinKeySpec::extended(VK_VOLUME_MUTE),
        Key::VolumeDown => WinKeySpec::extended(VK_VOLUME_DOWN),
        Key::VolumeUp => WinKeySpec::extended(VK_VOLUME_UP),
        Key::MediaNext => WinKeySpec::extended(VK_MEDIA_NEXT_TRACK),
        Key::MediaPrev => WinKeySpec::extended(VK_MEDIA_PREV_TRACK),
        Key::MediaPlayPause => WinKeySpec::extended(VK_MEDIA_PLAY_PAUSE),
    }
}

/// Exhaustively translates all 8 [`Modifier`] variants to Win32 virtual-key specs.
pub const fn translate_modifier(modifier: Modifier) -> WinKeySpec {
    match modifier {
        Modifier::LeftCtrl => WinKeySpec::standard(VK_LCONTROL),
        Modifier::RightCtrl => WinKeySpec::extended(VK_RCONTROL),
        Modifier::LeftShift => WinKeySpec::standard(VK_LSHIFT),
        // Right Shift uses its own scan code (0x36) and is not an extended key.
        Modifier::RightShift => WinKeySpec::standard(VK_RSHIFT),
        Modifier::LeftAlt => WinKeySpec::standard(VK_LMENU),
        Modifier::RightAlt => WinKeySpec::extended(VK_RMENU),
        Modifier::LeftWin => WinKeySpec::extended(VK_LWIN),
        Modifier::RightWin => WinKeySpec::extended(VK_RWIN),
    }
}

/// Returns `true` for generic or side-specific modifier virtual-key codes.
pub const fn is_modifier_vk(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

/// Reverse-translates a Win32 virtual-key code and extended-key flag back to Otto's [`Key`].
///
/// Uses [`Key::ALL`] and [`translate_key`] directly so forward and reverse mappings cannot
/// drift. Returns `None` for modifier-only or unsupported virtual-key codes.
pub fn vk_to_key(vk: VIRTUAL_KEY, extended: bool) -> Option<Key> {
    if is_modifier_vk(vk) {
        return None;
    }
    Key::ALL.iter().copied().find(|&key| {
        let spec = translate_key(key);
        spec.vk == vk && spec.extended == extended
    })
}

/// Builds a Win32 keyboard `INPUT` structure for a single [`InputEvent`].
pub fn build_input_event(event: InputEvent) -> INPUT {
    let spec = translate_input(event.input());
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if spec.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !event.is_down() {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: spec.vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_121_inputs_map_to_unique_vk_and_extended_pairs() {
        assert_eq!(Key::ALL.len(), 113);
        assert_eq!(Modifier::ALL.len(), 8);

        let mut seen: HashSet<(u16, bool)> = HashSet::new();
        for &key in Key::ALL {
            let spec = translate_key(key);
            assert_ne!(spec.vk.0, 0, "key {key} mapped to VK 0");
            assert!(
                seen.insert((spec.vk.0, spec.extended)),
                "duplicate (vk, extended) for key {key}: {spec:?}"
            );
        }
        for modifier in Modifier::ALL {
            let spec = translate_modifier(modifier);
            assert_ne!(spec.vk.0, 0, "modifier {modifier} mapped to VK 0");
            assert!(
                seen.insert((spec.vk.0, spec.extended)),
                "duplicate (vk, extended) for modifier {modifier}: {spec:?}"
            );
        }
        assert_eq!(seen.len(), 121);
    }

    #[test]
    fn left_right_modifiers_are_distinct_with_expected_extended_flags() {
        assert_eq!(
            translate_modifier(Modifier::LeftCtrl),
            WinKeySpec::standard(VK_LCONTROL)
        );
        assert_eq!(
            translate_modifier(Modifier::RightCtrl),
            WinKeySpec::extended(VK_RCONTROL)
        );
        assert_eq!(
            translate_modifier(Modifier::LeftShift),
            WinKeySpec::standard(VK_LSHIFT)
        );
        assert_eq!(
            translate_modifier(Modifier::RightShift),
            WinKeySpec::standard(VK_RSHIFT)
        );
        assert_eq!(
            translate_modifier(Modifier::LeftAlt),
            WinKeySpec::standard(VK_LMENU)
        );
        assert_eq!(
            translate_modifier(Modifier::RightAlt),
            WinKeySpec::extended(VK_RMENU)
        );
        assert_eq!(
            translate_modifier(Modifier::LeftWin),
            WinKeySpec::extended(VK_LWIN)
        );
        assert_eq!(
            translate_modifier(Modifier::RightWin),
            WinKeySpec::extended(VK_RWIN)
        );
    }

    #[test]
    fn numpad_and_top_row_are_distinct() {
        assert_ne!(translate_key(Key::Numpad0), translate_key(Key::Digit0));
        assert_ne!(translate_key(Key::NumpadEnter), translate_key(Key::Enter));
        assert_eq!(translate_key(Key::Enter), WinKeySpec::standard(VK_RETURN));
        assert_eq!(
            translate_key(Key::NumpadEnter),
            WinKeySpec::extended(VK_RETURN)
        );
        assert_eq!(
            translate_key(Key::NumpadDivide),
            WinKeySpec::extended(VK_DIVIDE)
        );
        assert_eq!(translate_key(Key::NumpadAdd), WinKeySpec::standard(VK_ADD));
    }

    #[test]
    fn navigation_and_system_extended_flags() {
        for key in [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::Insert,
            Key::Delete,
            Key::PrintScreen,
            Key::NumLock,
        ] {
            assert!(
                translate_key(key).extended,
                "{key} must set KEYEVENTF_EXTENDEDKEY"
            );
        }
        for key in [
            Key::ScrollLock,
            Key::PauseBreak,
            Key::CapsLock,
            Key::Space,
            Key::Tab,
        ] {
            assert!(
                !translate_key(key).extended,
                "{key} must not set KEYEVENTF_EXTENDEDKEY"
            );
        }
    }

    #[test]
    fn vk_to_key_round_trips_all_113_keys_and_rejects_modifiers() {
        for &key in Key::ALL {
            let spec = translate_key(key);
            assert_eq!(
                vk_to_key(spec.vk, spec.extended),
                Some(key),
                "round-trip failed for {key}"
            );
        }
        assert_eq!(vk_to_key(VK_RETURN, false), Some(Key::Enter));
        assert_eq!(vk_to_key(VK_RETURN, true), Some(Key::NumpadEnter));
        assert_eq!(vk_to_key(VK_DIVIDE, true), Some(Key::NumpadDivide));
        assert!(is_modifier_vk(VK_CONTROL));
        assert!(is_modifier_vk(VK_LSHIFT));
        assert!(is_modifier_vk(VK_RWIN));
        assert_eq!(vk_to_key(VK_CONTROL, false), None);
        assert_eq!(vk_to_key(VK_LSHIFT, false), None);
    }
}
