#![forbid(unsafe_code)]
//! Platform-independent hotkey registration events, IDs, and error types.

use std::fmt;

use super::conflict::{ControlHotkeyRole, HotkeyBinding};

/// Win32 `ERROR_HOTKEY_ALREADY_REGISTERED`.
pub const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

/// Base Win32 registration ID for profile-specific global switch hotkeys.
pub const PROFILE_HOTKEY_ID_BASE: i32 = 100;

/// Event emitted by the global hotkey message thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyEvent {
    Pressed(ControlHotkeyRole),
    ProfilePressed(usize),
}

/// Errors reported when starting or registering global control hotkeys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    RegistrationFailed {
        role: ControlHotkeyRole,
        binding: HotkeyBinding,
        code: u32,
        detail: String,
    },
    DuplicateBinding {
        binding: HotkeyBinding,
    },
    EmergencyStopUnavailable {
        detail: String,
    },
    ThreadSpawnFailed {
        detail: String,
    },
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::RegistrationFailed { detail, .. } => f.write_str(detail),
            HotkeyError::DuplicateBinding { binding } => {
                write!(f, "Duplicate control hotkey binding: {binding}.")
            }
            HotkeyError::EmergencyStopUnavailable { detail } => {
                write!(f, "Emergency Stop hotkey is unavailable: {detail}")
            }
            HotkeyError::ThreadSpawnFailed { detail } => {
                write!(f, "Failed to start hotkey thread: {detail}")
            }
        }
    }
}

impl std::error::Error for HotkeyError {}

/// Maps a control hotkey role to its stable Win32 registration ID.
pub const fn hotkey_id(role: ControlHotkeyRole) -> i32 {
    match role {
        ControlHotkeyRole::Toggle => 1,
        ControlHotkeyRole::EmergencyStop => 2,
    }
}

/// Reverse lookup from a Win32 `WM_HOTKEY` ID to its [`ControlHotkeyRole`].
pub const fn role_from_id(id: i32) -> Option<ControlHotkeyRole> {
    match id {
        1 => Some(ControlHotkeyRole::Toggle),
        2 => Some(ControlHotkeyRole::EmergencyStop),
        _ => None,
    }
}

/// Maps a profile index to its Win32 `RegisterHotKey` ID.
pub const fn profile_hotkey_id(index: usize) -> i32 {
    PROFILE_HOTKEY_ID_BASE + index as i32
}

/// Reverse lookup from a Win32 `WM_HOTKEY` ID to its profile index.
pub const fn profile_index_from_id(id: i32) -> Option<usize> {
    if id >= PROFILE_HOTKEY_ID_BASE {
        Some((id - PROFILE_HOTKEY_ID_BASE) as usize)
    } else {
        None
    }
}

/// Formats a Win32 `RegisterHotKey` error code into a structured [`HotkeyError`].
pub fn hotkey_error_from_win32(
    role: ControlHotkeyRole,
    binding: HotkeyBinding,
    error_code: u32,
) -> HotkeyError {
    let detail = if error_code == ERROR_HOTKEY_ALREADY_REGISTERED {
        format!("{role} hotkey ({binding}) is already used by another program.")
    } else {
        format!("Could not register {role} hotkey ({binding}) (Win32 error {error_code}).")
    };
    HotkeyError::RegistrationFailed {
        role,
        binding,
        code: error_code,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::conflict::HotkeyModifiers;
    use crate::input::key::Key;

    #[test]
    fn hotkey_id_round_trips() {
        assert_eq!(
            role_from_id(hotkey_id(ControlHotkeyRole::Toggle)),
            Some(ControlHotkeyRole::Toggle)
        );
        assert_eq!(
            role_from_id(hotkey_id(ControlHotkeyRole::EmergencyStop)),
            Some(ControlHotkeyRole::EmergencyStop)
        );
        assert_eq!(role_from_id(0), None);
        assert_eq!(role_from_id(99), None);
    }

    #[test]
    fn win32_1409_error_mentions_already_used_by_another_program() {
        let binding = HotkeyBinding {
            role: ControlHotkeyRole::EmergencyStop,
            key: Key::F9,
            modifiers: HotkeyModifiers::NONE,
        };
        let err = hotkey_error_from_win32(
            ControlHotkeyRole::EmergencyStop,
            binding,
            ERROR_HOTKEY_ALREADY_REGISTERED,
        );
        assert!(err.to_string().contains("already used by another program"));
        assert!(err.to_string().contains("F9"));

        let other = hotkey_error_from_win32(ControlHotkeyRole::Toggle, binding, 5);
        assert!(other.to_string().contains("Win32 error 5"));
    }
}
