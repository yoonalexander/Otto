#![forbid(unsafe_code)]
//! Pure key-capture evaluation helper (no global hooks, zero OS calls).

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_ESCAPE};

use crate::input::key::Key;
use crate::input::win::translate::{is_modifier_vk, vk_to_key};

/// Outcome of processing a single focused key-down event during key capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureResult {
    Captured {
        key: Key,
        ctrl: bool,
        shift: bool,
        alt: bool,
        win: bool,
    },
    Cancelled,
}

/// Evaluates a single key press received by the focused capture window.
///
/// - Bare `Escape` cancels capture cleanly.
/// - Modifier-only presses return `None` so capture waits for the primary key.
/// - Supported keys return `Some(CaptureResult::Captured { .. })`.
/// - Unsupported keys return `None`.
pub fn evaluate_capture_key(
    vk: VIRTUAL_KEY,
    extended: bool,
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
) -> Option<CaptureResult> {
    if vk == VK_ESCAPE && !ctrl && !shift && !alt && !win {
        return Some(CaptureResult::Cancelled);
    }
    if is_modifier_vk(vk) {
        return None;
    }
    let key = vk_to_key(vk, extended)?;
    Some(CaptureResult::Captured {
        key,
        ctrl,
        shift,
        alt,
        win,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_RETURN, VK_S};

    #[test]
    fn escape_cancels_and_bare_modifier_waits() {
        assert_eq!(
            evaluate_capture_key(VK_ESCAPE, false, false, false, false, false),
            Some(CaptureResult::Cancelled)
        );
        assert_eq!(
            evaluate_capture_key(VK_LCONTROL, false, true, false, false, false),
            None
        );
    }

    #[test]
    fn captures_chord_and_extended_numpad_enter() {
        assert_eq!(
            evaluate_capture_key(VK_S, false, true, true, false, false),
            Some(CaptureResult::Captured {
                key: Key::S,
                ctrl: true,
                shift: true,
                alt: false,
                win: false,
            })
        );
        assert_eq!(
            evaluate_capture_key(VK_RETURN, true, false, false, false, false),
            Some(CaptureResult::Captured {
                key: Key::NumpadEnter,
                ctrl: false,
                shift: false,
                alt: false,
                win: false,
            })
        );
    }
}
