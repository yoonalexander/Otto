//! Keyboard and mouse input description, dispatch and held-input tracking.
//!
//! Currently implements the platform-independent keyboard model ([`key`], [`keyboard`]),
//! typed events and chord expansion ([`event`]), the [`sink::InputSink`] contract,
//! held-input tracking and cleanup ([`held`]), the deterministic [`mock::MockInput`],
//! and the Win32 keyboard `SendInput` backend ([`win`]).
//! Mouse support arrives in P1-5 (see ROADMAP.md).

pub mod event;
pub mod held;
pub mod key;
pub mod keyboard;
pub mod mock;
pub mod sink;
pub mod win;
