#![forbid(unsafe_code)]
//! Pure monitor-relative ↔ virtual-desktop coordinate conversion and topology revalidation.
//!
//! Saved positions store a [`MonitorId`] and physical pixel offsets relative to that
//! monitor's top-left corner (`rel_x`, `rel_y`). Lookups match strictly by [`MonitorId`]
//! and never silently redirect to another monitor or the primary display.

use std::fmt;

use super::model::{DEFAULT_DPI, MonitorId, MonitorInfo, MonitorRect};

/// Display-independent saved target position in monitor-relative physical pixels.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MonitorTarget {
    pub monitor_id: MonitorId,
    pub rel_x: i32,
    pub rel_y: i32,
}

/// Errors returned during coordinate conversion or topology revalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinateError {
    /// No currently connected monitor matches `monitor_id`.
    MonitorNotFound { monitor_id: MonitorId },
    /// Coordinates fall outside the target monitor's bounds (e.g. after resolution change).
    OutOfBounds {
        monitor_id: MonitorId,
        x: i32,
        y: i32,
        bounds: MonitorRect,
    },
    /// Virtual-desktop point does not lie inside any active monitor rectangle.
    PointNotOnAnyMonitor { x: i32, y: i32 },
}

impl fmt::Display for CoordinateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoordinateError::MonitorNotFound { monitor_id } => {
                write!(f, "Monitor '{monitor_id}' is not connected.")
            }
            CoordinateError::OutOfBounds {
                monitor_id,
                x,
                y,
                bounds,
            } => write!(
                f,
                "Point ({x}, {y}) is outside monitor '{monitor_id}' bounds ({}x{} at {}, {}).",
                bounds.width, bounds.height, bounds.left, bounds.top
            ),
            CoordinateError::PointNotOnAnyMonitor { x, y } => {
                write!(f, "Point ({x}, {y}) is not on any active monitor.")
            }
        }
    }
}

impl std::error::Error for CoordinateError {}

/// Converts a virtual-desktop physical pixel coordinate into a [`MonitorTarget`] on the
/// containing monitor.
pub fn virtual_to_target(
    x: i32,
    y: i32,
    monitors: &[MonitorInfo],
) -> Result<MonitorTarget, CoordinateError> {
    let Some(monitor) = monitors.iter().find(|m| m.bounds.contains(x, y)) else {
        return Err(CoordinateError::PointNotOnAnyMonitor { x, y });
    };
    let rel_x = i32::try_from(i64::from(x) - i64::from(monitor.bounds.left)).map_err(|_| {
        CoordinateError::OutOfBounds {
            monitor_id: monitor.id.clone(),
            x,
            y,
            bounds: monitor.bounds,
        }
    })?;
    let rel_y = i32::try_from(i64::from(y) - i64::from(monitor.bounds.top)).map_err(|_| {
        CoordinateError::OutOfBounds {
            monitor_id: monitor.id.clone(),
            x,
            y,
            bounds: monitor.bounds,
        }
    })?;
    Ok(MonitorTarget {
        monitor_id: monitor.id.clone(),
        rel_x,
        rel_y,
    })
}

/// Converts a saved [`MonitorTarget`] back to virtual-desktop physical pixels.
///
/// Looks up strictly by [`MonitorId`] and never falls back to another monitor.
pub fn target_to_virtual(
    target: &MonitorTarget,
    monitors: &[MonitorInfo],
) -> Result<(i32, i32), CoordinateError> {
    let Some(monitor) = monitors.iter().find(|m| m.id == target.monitor_id) else {
        return Err(CoordinateError::MonitorNotFound {
            monitor_id: target.monitor_id.clone(),
        });
    };

    if monitor.bounds.width <= 0
        || monitor.bounds.height <= 0
        || target.rel_x < 0
        || target.rel_y < 0
        || target.rel_x >= monitor.bounds.width
        || target.rel_y >= monitor.bounds.height
    {
        return Err(CoordinateError::OutOfBounds {
            monitor_id: target.monitor_id.clone(),
            x: target.rel_x,
            y: target.rel_y,
            bounds: monitor.bounds,
        });
    }

    let x =
        i32::try_from(i64::from(monitor.bounds.left) + i64::from(target.rel_x)).map_err(|_| {
            CoordinateError::OutOfBounds {
                monitor_id: target.monitor_id.clone(),
                x: target.rel_x,
                y: target.rel_y,
                bounds: monitor.bounds,
            }
        })?;
    let y =
        i32::try_from(i64::from(monitor.bounds.top) + i64::from(target.rel_y)).map_err(|_| {
            CoordinateError::OutOfBounds {
                monitor_id: target.monitor_id.clone(),
                x: target.rel_x,
                y: target.rel_y,
                bounds: monitor.bounds,
            }
        })?;
    Ok((x, y))
}

/// Revalidates all saved targets against the current monitor topology.
///
/// Returns `(index, error)` for every target that is no longer valid (empty = all valid).
pub fn revalidate_targets(
    targets: &[MonitorTarget],
    monitors: &[MonitorInfo],
) -> Vec<(usize, CoordinateError)> {
    targets
        .iter()
        .enumerate()
        .filter_map(|(idx, target)| {
            target_to_virtual(target, monitors)
                .err()
                .map(|err| (idx, err))
        })
        .collect()
}

/// Converts a logical coordinate (at 96 DPI) to physical pixels at `dpi`.
/// Falls back to [`DEFAULT_DPI`] when `dpi == 0`.
pub fn logical_to_physical(coord: i32, dpi: u32) -> i32 {
    let eff_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi } as i64;
    let base = i64::from(DEFAULT_DPI);
    let num = i64::from(coord) * eff_dpi;
    let rounded = if num >= 0 {
        (num + base / 2) / base
    } else {
        (num - base / 2) / base
    };
    rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Converts a physical pixel coordinate at `dpi` back to logical units (at 96 DPI).
/// Falls back to [`DEFAULT_DPI`] when `dpi == 0`.
pub fn physical_to_logical(coord: i32, dpi: u32) -> i32 {
    let eff_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi } as i64;
    let base = i64::from(DEFAULT_DPI);
    let num = i64::from(coord) * base;
    let rounded = if num >= 0 {
        (num + eff_dpi / 2) / eff_dpi
    } else {
        (num - eff_dpi / 2) / eff_dpi
    };
    rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, left: i32, top: i32, width: i32, height: i32, dpi: u32) -> MonitorInfo {
        let bounds = MonitorRect {
            left,
            top,
            width,
            height,
        };
        MonitorInfo {
            id: MonitorId(id.to_string()),
            bounds,
            work_area: bounds,
            is_primary: left == 0 && top == 0,
            dpi_x: dpi,
            dpi_y: dpi,
        }
    }

    fn sample_monitors() -> Vec<MonitorInfo> {
        vec![
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080, 96),
            mon("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080, 144),
            mon("\\\\.\\DISPLAY3", 0, -1440, 1080, 1440, 192), // above + portrait
        ]
    }

    #[test]
    fn round_trip_across_positive_negative_and_portrait_monitors() {
        let monitors = sample_monitors();
        for &(x, y, expected_id) in &[
            (100, 200, "\\\\.\\DISPLAY1"),
            (1919, 1079, "\\\\.\\DISPLAY1"),
            (-1920, 0, "\\\\.\\DISPLAY2"),
            (-1, 1079, "\\\\.\\DISPLAY2"),
            (540, -720, "\\\\.\\DISPLAY3"),
            (1079, -1, "\\\\.\\DISPLAY3"),
        ] {
            let target = virtual_to_target(x, y, &monitors).unwrap();
            assert_eq!(target.monitor_id.0, expected_id);
            let back = target_to_virtual(&target, &monitors).unwrap();
            assert_eq!(back, (x, y));
        }
    }

    #[test]
    fn disconnected_monitor_returns_not_found_never_redirects() {
        let full = sample_monitors();
        let target = virtual_to_target(-500, 300, &full).unwrap();
        assert_eq!(target.monitor_id.0, "\\\\.\\DISPLAY2");

        let only_primary = vec![mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080, 96)];
        assert_eq!(
            target_to_virtual(&target, &only_primary).unwrap_err(),
            CoordinateError::MonitorNotFound {
                monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string())
            }
        );
    }

    #[test]
    fn shrunk_monitor_returns_out_of_bounds() {
        let target = MonitorTarget {
            monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
            rel_x: 1800,
            rel_y: 900,
        };
        let shrunk = vec![mon("\\\\.\\DISPLAY1", 0, 0, 1280, 720, 96)];
        assert_eq!(
            target_to_virtual(&target, &shrunk).unwrap_err(),
            CoordinateError::OutOfBounds {
                monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                x: 1800,
                y: 900,
                bounds: shrunk[0].bounds,
            }
        );
    }

    #[test]
    fn point_in_gap_between_monitors_fails() {
        let monitors = vec![
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080, 96),
            mon("\\\\.\\DISPLAY2", 2000, 0, 1920, 1080, 96),
        ];
        assert_eq!(
            virtual_to_target(1950, 500, &monitors).unwrap_err(),
            CoordinateError::PointNotOnAnyMonitor { x: 1950, y: 500 }
        );
    }

    #[test]
    fn revalidate_targets_reports_all_invalid_indices() {
        let monitors = vec![mon("\\\\.\\DISPLAY1", 0, 0, 1280, 720, 96)];
        let targets = vec![
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                rel_x: 100,
                rel_y: 100,
            },
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string()),
                rel_x: 10,
                rel_y: 10,
            },
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                rel_x: 1500,
                rel_y: 100,
            },
        ];
        let invalid = revalidate_targets(&targets, &monitors);
        assert_eq!(invalid.len(), 2);
        assert_eq!(invalid[0].0, 1);
        assert!(matches!(
            invalid[0].1,
            CoordinateError::MonitorNotFound { .. }
        ));
        assert_eq!(invalid[1].0, 2);
        assert!(matches!(invalid[1].1, CoordinateError::OutOfBounds { .. }));
    }

    #[test]
    fn mixed_dpi_scaling_and_zero_fallback() {
        assert_eq!(logical_to_physical(100, 96), 100);
        assert_eq!(physical_to_logical(100, 96), 100);

        assert_eq!(logical_to_physical(100, 144), 150);
        assert_eq!(physical_to_logical(150, 144), 100);

        assert_eq!(logical_to_physical(100, 192), 200);
        assert_eq!(physical_to_logical(200, 192), 100);

        assert_eq!(logical_to_physical(-100, 144), -150);
        assert_eq!(physical_to_logical(-150, 144), -100);

        // Fallback to 96 DPI when dpi == 0.
        assert_eq!(logical_to_physical(120, 0), 120);
        assert_eq!(physical_to_logical(120, 0), 120);
    }
}
