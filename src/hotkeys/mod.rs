#![forbid(unsafe_code)]
//! Global hotkey registration, conflict validation, and event forwarding.

pub mod conflict;

pub use conflict::{
    ControlHotkeyRole, HotkeyBinding, HotkeyConflict, HotkeyModifiers, RuntimeHotkeyGuard,
    effective_modifiers, validate_actions_against_hotkeys, validate_hotkey_bindings,
};
