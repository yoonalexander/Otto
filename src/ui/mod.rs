//! User interface (native Win32 spike for P3-0; zero external GUI crates).
//!
//! Pure spike model lives in [`model`] (`#![forbid(unsafe_code)]`).
//! Native Win32 window implementation lives in [`win`].

pub mod capture;
pub mod draw;
pub mod dropdown;
pub mod instance;
pub mod menu;
pub mod model;
pub mod scroll;
pub mod win;
