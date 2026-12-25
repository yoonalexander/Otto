#![forbid(unsafe_code)]
//! The keyboard dispatch abstraction.
//!
//! # Dispatch contract
//! [`InputSink::dispatch`] receives an ordered batch of events.
//! - Events are submitted, and must be accepted, in order.
//! - `Ok(())` means **every** event in the batch was accepted.
//! - `Err(DispatchError::Failed)` means **zero** events were accepted.
//! - `Err(DispatchError::Partial { accepted, .. })` means exactly the first `accepted`
//!   events were accepted and the rest were not; `0 < accepted < batch length`.
//! - "Accepted" means the operating system took the event for injection. It does **not**
//!   mean the target application processed it.
//! - A sink must not retry internally; retry policy belongs to higher layers.
//!
//! A sink may violate the contract (for example report `accepted >= batch length` in an
//! error). Callers must treat that as an *invalid response* and fail closed; see
//! [`super::held`].

use std::fmt;

use super::event::InputEvent;

/// A destination for keyboard events (the Win32 backend later, a mock in tests).
pub trait InputSink {
    /// Submits `events` in order. See the module documentation for the contract.
    fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError>;
}

/// A destination for Unicode text typing (never logs or retains the typed text).
pub trait TextSink {
    /// Types `text` as Unicode key events without using the clipboard or retrying internally.
    fn type_text(&mut self, text: &str) -> Result<(), DispatchError>;
}

/// Why a batch was not fully accepted, preserving how many leading events were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchError {
    /// No event was accepted.
    Failed { detail: String },
    /// Only the first `accepted` events were accepted.
    Partial { accepted: usize, detail: String },
}

impl DispatchError {
    /// Number of leading events the sink *claims* were accepted.
    pub const fn claimed_accepted(&self) -> usize {
        match self {
            DispatchError::Failed { .. } => 0,
            DispatchError::Partial { accepted, .. } => *accepted,
        }
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DispatchError::Failed { detail } => {
                write!(f, "The input was not accepted by Windows: {detail}")
            }
            DispatchError::Partial { accepted, detail } => write!(
                f,
                "Only the first {accepted} input event(s) were accepted: {detail}"
            ),
        }
    }
}

impl std::error::Error for DispatchError {}
