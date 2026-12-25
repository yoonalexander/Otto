#![forbid(unsafe_code)]
//! Deadline scheduling logic and clock abstraction (no Win32, no GUI).

pub mod clock;
pub mod interval;
pub mod schedule;
pub mod sequence;
