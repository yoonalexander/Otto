#![forbid(unsafe_code)]
//! Pure, platform-independent monitor topology types and [`DisplayProvider`] trait.

use std::fmt;

/// Default/fallback DPI when per-monitor DPI cannot be queried.
pub const DEFAULT_DPI: u32 = 96;

/// Stable monitor identifier (OS device name such as `\\.\DISPLAY1`, never array index).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MonitorId(pub String);

impl fmt::Display for MonitorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Axis-aligned rectangle in physical virtual-desktop pixels.
///
/// Negative `left`/`top` values represent monitors positioned left of or above the primary
/// display. `right()` and `bottom()` are exclusive bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MonitorRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl MonitorRect {
    /// Exclusive right edge (`left + width`), saturating on `i32` overflow.
    pub const fn right(&self) -> i32 {
        self.left.saturating_add(self.width)
    }

    /// Exclusive bottom edge (`top + height`), saturating on `i32` overflow.
    pub const fn bottom(&self) -> i32 {
        self.top.saturating_add(self.height)
    }

    /// Returns `true` when `(x, y)` lies within `[left, left + width) × [top, top + height)`.
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        if self.width <= 0 || self.height <= 0 {
            return false;
        }
        let xi = x as i64;
        let yi = y as i64;
        let left = self.left as i64;
        let top = self.top as i64;
        xi >= left && xi < left + self.width as i64 && yi >= top && yi < top + self.height as i64
    }
}

/// Metadata for a single display monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: MonitorId,
    pub bounds: MonitorRect,
    pub work_area: MonitorRect,
    pub is_primary: bool,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

/// Errors returned when querying monitor topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayError {
    /// The platform monitor enumeration call failed.
    EnumerationFailed { detail: String },
    /// Enumeration succeeded but reported zero monitors.
    NoMonitorsFound,
}

impl fmt::Display for DisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisplayError::EnumerationFailed { detail } => {
                write!(f, "Failed to enumerate displays: {detail}")
            }
            DisplayError::NoMonitorsFound => f.write_str("No active displays were found."),
        }
    }
}

impl std::error::Error for DisplayError {}

/// Sorts monitors deterministically: primary first, then `(bounds.left, bounds.top, id)`.
pub fn sort_monitors(monitors: &mut [MonitorInfo]) {
    monitors.sort_by(|a, b| {
        (!a.is_primary)
            .cmp(&(!b.is_primary))
            .then_with(|| a.bounds.left.cmp(&b.bounds.left))
            .then_with(|| a.bounds.top.cmp(&b.bounds.top))
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
}

/// Abstraction over OS monitor topology enumeration.
pub trait DisplayProvider {
    fn monitors(&self) -> Result<Vec<MonitorInfo>, DisplayError>;
}

/// Deterministic in-memory [`DisplayProvider`] for unit tests (zero OS calls).
#[derive(Debug, Clone)]
pub struct MockDisplayProvider {
    result: Result<Vec<MonitorInfo>, DisplayError>,
}

impl MockDisplayProvider {
    pub fn new(monitors: Vec<MonitorInfo>) -> Self {
        Self {
            result: Ok(monitors),
        }
    }

    pub fn failing(err: DisplayError) -> Self {
        Self { result: Err(err) }
    }
}

impl DisplayProvider for MockDisplayProvider {
    fn monitors(&self) -> Result<Vec<MonitorInfo>, DisplayError> {
        let mut list = self.result.clone()?;
        if list.is_empty() {
            return Err(DisplayError::NoMonitorsFound);
        }
        sort_monitors(&mut list);
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(
        id: &str,
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        is_primary: bool,
    ) -> MonitorInfo {
        let rect = MonitorRect {
            left,
            top,
            width,
            height,
        };
        MonitorInfo {
            id: MonitorId(id.to_string()),
            bounds: rect,
            work_area: rect,
            is_primary,
            dpi_x: DEFAULT_DPI,
            dpi_y: DEFAULT_DPI,
        }
    }

    #[test]
    fn monitor_rect_contains_positive_negative_and_exclusive_edges() {
        let primary = MonitorRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(primary.right(), 1920);
        assert_eq!(primary.bottom(), 1080);
        assert!(primary.contains(0, 0));
        assert!(primary.contains(1919, 1079));
        assert!(!primary.contains(1920, 0));
        assert!(!primary.contains(0, 1080));
        assert!(!primary.contains(-1, 0));

        let left_mon = MonitorRect {
            left: -1920,
            top: -100,
            width: 1920,
            height: 1080,
        };
        assert_eq!(left_mon.right(), 0);
        assert_eq!(left_mon.bottom(), 980);
        assert!(left_mon.contains(-1920, -100));
        assert!(left_mon.contains(-1, 979));
        assert!(!left_mon.contains(0, 0));
        assert!(!left_mon.contains(-1921, 0));

        let empty = MonitorRect {
            left: 0,
            top: 0,
            width: 0,
            height: 1080,
        };
        assert!(!empty.contains(0, 0));
    }

    #[test]
    fn sort_monitors_places_primary_first_then_origin_then_id() {
        let mut list = vec![
            mon("\\\\.\\DISPLAY3", 1920, 0, 1920, 1080, false),
            mon("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080, false),
            mon("\\\\.\\DISPLAY1", 0, 0, 2560, 1440, true),
            mon("\\\\.\\DISPLAY0", -1920, 0, 1920, 1080, false),
        ];
        sort_monitors(&mut list);
        let ids: Vec<&str> = list.iter().map(|m| m.id.0.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "\\\\.\\DISPLAY1",
                "\\\\.\\DISPLAY0",
                "\\\\.\\DISPLAY2",
                "\\\\.\\DISPLAY3",
            ]
        );
    }

    #[test]
    fn mock_display_provider_returns_sorted_multi_monitor_and_errors() {
        let provider = MockDisplayProvider::new(vec![
            mon("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080, false),
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080, true),
        ]);
        let list = provider.monitors().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].is_primary);
        assert_eq!(list[1].bounds.left, -1920);

        let empty = MockDisplayProvider::new(Vec::new());
        assert_eq!(empty.monitors().unwrap_err(), DisplayError::NoMonitorsFound);

        let err = DisplayError::EnumerationFailed {
            detail: "simulated".to_string(),
        };
        assert_eq!(
            MockDisplayProvider::failing(err.clone())
                .monitors()
                .unwrap_err(),
            err
        );
    }
}
