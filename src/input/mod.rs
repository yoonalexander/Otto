//! Keyboard and mouse input description, dispatch and held-input tracking.
//!
//! Currently implements the platform-independent keyboard model ([`key`], [`keyboard`]),
//! typed events and chord expansion ([`event`]), the [`sink::InputSink`] contract,
//! held-input tracking and cleanup ([`held`]), the deterministic [`mock::MockInput`],
//! the pure mouse model and held-button tracker ([`mouse`]), and the Win32 `SendInput`
//! keyboard and mouse backends ([`win`]).

pub mod event;
pub mod held;
pub mod key;
pub mod keyboard;
pub mod mock;
pub mod mouse;
pub mod sink;
pub mod win;
