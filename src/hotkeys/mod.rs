//! Global hotkey registration, conflict validation, and event forwarding.
//!
//! Pure conflict validation lives in [`conflict`] (`#![forbid(unsafe_code)]`),
//! registration contracts live in [`backend`] (`#![forbid(unsafe_code)]`), and
//! Win32 `RegisterHotKey` message-thread handling lives in [`win`].

pub mod backend;
pub mod conflict;
pub mod win;

pub use backend::{
    ERROR_HOTKEY_ALREADY_REGISTERED, HotkeyError, HotkeyEvent, hotkey_error_from_win32, hotkey_id,
    role_from_id,
};
pub use conflict::{
    ControlHotkeyRole, HotkeyBinding, HotkeyConflict, HotkeyModifiers, RuntimeHotkeyGuard,
    effective_modifiers, validate_actions_against_hotkeys, validate_hotkey_bindings,
};
