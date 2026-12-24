//! Keyboard and mouse input description, dispatch and held-input tracking.
//!
//! Currently only the pure keyboard model exists ([`key`], [`keyboard`]). Dispatch,
//! held-input tracking and the Win32 backend arrive in later work packages
//! (see ROADMAP.md).

pub mod key;
pub mod keyboard;
