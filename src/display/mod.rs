//! Monitor topology and coordinate conversion.
//!
//! Pure types and [`DisplayProvider`] live in [`model`] (`#![forbid(unsafe_code)]`).
//! Live Win32 enumeration lives in [`win`].

pub mod color;
pub mod color_win;
pub mod coords;
pub mod focus;
pub mod focus_win;
pub mod model;
pub mod picker;
pub mod topology;
pub mod win;

pub use color::{
    ColorMatchMode, MockScreenColorProvider, PixelCondition, RgbColor, ScreenColorProvider,
};
pub use color_win::WinScreenColorProvider;

pub use coords::{
    CoordinateError, MonitorTarget, logical_to_physical, physical_to_logical, revalidate_targets,
    target_to_virtual, virtual_to_target,
};
pub use focus::{
    FocusLossPolicy, ForegroundProvider, ForegroundWindowInfo, MockForegroundProvider,
    TargetWindowRule, virtual_to_window, window_to_virtual,
};
pub use focus_win::WinForegroundProvider;
pub use model::{
    DEFAULT_DPI, DisplayError, DisplayProvider, MockDisplayProvider, MonitorId, MonitorInfo,
    MonitorRect, sort_monitors,
};
pub use picker::{PickerOutcome, confirm_pick, format_picker_overlay_label};
pub use topology::{TopologyGuard, TopologyStatus};
