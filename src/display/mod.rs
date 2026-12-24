//! Monitor topology and coordinate conversion.
//!
//! Pure types and [`DisplayProvider`] live in [`model`] (`#![forbid(unsafe_code)]`).
//! Live Win32 enumeration lives in [`win`].

pub mod model;
pub mod win;

pub use model::{
    DEFAULT_DPI, DisplayError, DisplayProvider, MockDisplayProvider, MonitorId, MonitorInfo,
    MonitorRect, sort_monitors,
};
