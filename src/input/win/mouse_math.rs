#![forbid(unsafe_code)]
//! Pure virtual-desktop coordinate normalization and cursor-restore policy helpers.

use std::fmt;

/// Bounds of the Windows virtual desktop in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDesktopBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Normalized coordinates in `[0..=65535]` for Win32
/// `MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormalizedPoint {
    pub dx: i32,
    pub dy: i32,
}

/// Returned when virtual-desktop dimensions are invalid (`<= 0`) or a point falls
/// outside the virtual desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundsError {
    InvalidDimensions {
        width: i32,
        height: i32,
    },
    OutOfBounds {
        x: i32,
        y: i32,
        bounds: VirtualDesktopBounds,
    },
}

impl fmt::Display for BoundsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BoundsError::InvalidDimensions { width, height } => write!(
                f,
                "Invalid virtual desktop dimensions ({width}x{height}); width and height must be positive"
            ),
            BoundsError::OutOfBounds { x, y, bounds } => write!(
                f,
                "Mouse target ({x}, {y}) is outside virtual desktop bounds (left={}, top={}, width={}, height={})",
                bounds.left, bounds.top, bounds.width, bounds.height
            ),
        }
    }
}

impl std::error::Error for BoundsError {}

/// Validates that `(x, y)` lies strictly within `bounds` (`left <= x < left + width` and
/// `top <= y < top + height`) using `i64` arithmetic to avoid overflow.
pub fn validate_point_in_bounds(
    x: i32,
    y: i32,
    bounds: VirtualDesktopBounds,
) -> Result<(), BoundsError> {
    if bounds.width <= 0 || bounds.height <= 0 {
        return Err(BoundsError::InvalidDimensions {
            width: bounds.width,
            height: bounds.height,
        });
    }
    let min_x = i64::from(bounds.left);
    let max_x = min_x + i64::from(bounds.width);
    let min_y = i64::from(bounds.top);
    let max_y = min_y + i64::from(bounds.height);
    let px = i64::from(x);
    let py = i64::from(y);
    if px < min_x || px >= max_x || py < min_y || py >= max_y {
        return Err(BoundsError::OutOfBounds { x, y, bounds });
    }
    Ok(())
}

/// Converts a virtual-desktop pixel coordinate `(x, y)` into Win32 normalized `[0..=65535]`
/// space for `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.
///
/// Out-of-bounds coordinates are clamped to the virtual-desktop rectangle. Returns
/// [`BoundsError::InvalidDimensions`] when `bounds.width <= 0 || bounds.height <= 0`.
pub fn normalize_virtual_desktop(
    x: i32,
    y: i32,
    bounds: VirtualDesktopBounds,
) -> Result<NormalizedPoint, BoundsError> {
    if bounds.width <= 0 || bounds.height <= 0 {
        return Err(BoundsError::InvalidDimensions {
            width: bounds.width,
            height: bounds.height,
        });
    }

    Ok(NormalizedPoint {
        dx: normalize_axis(x, bounds.left, bounds.width),
        dy: normalize_axis(y, bounds.top, bounds.height),
    })
}

fn normalize_axis(coord: i32, origin: i32, size: i32) -> i32 {
    if size <= 1 {
        return 0;
    }
    let min = i64::from(origin);
    let span = i64::from(size) - 1;
    let max = min + span;
    let clamped = i64::from(coord).clamp(min, max);
    let offset = clamped - min;
    // Rounded integer mapping onto [0, 65535].
    let scaled = (offset * 65_535 + span / 2) / span;
    scaled.clamp(0, 65_535) as i32
}

/// Decides whether Otto should restore the cursor after a click.
///
/// Returns `true` only when `current_pos` is still within `tolerance_px` (per axis) of
/// `expected_target`. If the user physically moved the pointer further away during the
/// click/hold, Otto avoids overriding that movement.
pub fn should_restore_cursor(
    expected_target: (i32, i32),
    current_pos: (i32, i32),
    tolerance_px: u32,
) -> bool {
    let dx = (i64::from(current_pos.0) - i64::from(expected_target.0)).unsigned_abs();
    let dy = (i64::from(current_pos.1) - i64::from(expected_target.1)).unsigned_abs();
    let tol = u64::from(tolerance_px);
    dx <= tol && dy <= tol
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_primary_monitor_origin_and_edges() {
        let bounds = VirtualDesktopBounds {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            normalize_virtual_desktop(0, 0, bounds).unwrap(),
            NormalizedPoint { dx: 0, dy: 0 }
        );
        assert_eq!(
            normalize_virtual_desktop(1919, 1079, bounds).unwrap(),
            NormalizedPoint {
                dx: 65_535,
                dy: 65_535
            }
        );
    }

    #[test]
    fn normalize_negative_multi_monitor_origin() {
        let bounds = VirtualDesktopBounds {
            left: -1920,
            top: -1080,
            width: 3840,
            height: 2160,
        };
        assert_eq!(
            normalize_virtual_desktop(-1920, -1080, bounds).unwrap(),
            NormalizedPoint { dx: 0, dy: 0 }
        );
        assert_eq!(
            normalize_virtual_desktop(1919, 1079, bounds).unwrap(),
            NormalizedPoint {
                dx: 65_535,
                dy: 65_535
            }
        );
        let center = normalize_virtual_desktop(0, 0, bounds).unwrap();
        assert!((32_700..=32_850).contains(&center.dx));
        assert!((32_700..=32_850).contains(&center.dy));
    }

    #[test]
    fn normalize_clamps_out_of_bounds_and_handles_unit_size() {
        let bounds = VirtualDesktopBounds {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            normalize_virtual_desktop(-500, 9999, bounds).unwrap(),
            NormalizedPoint { dx: 0, dy: 65_535 }
        );
        let unit = VirtualDesktopBounds {
            left: 10,
            top: 20,
            width: 1,
            height: 1,
        };
        assert_eq!(
            normalize_virtual_desktop(10, 20, unit).unwrap(),
            NormalizedPoint { dx: 0, dy: 0 }
        );
    }

    #[test]
    fn normalize_rejects_invalid_bounds() {
        for (width, height) in [(0, 1080), (1920, 0), (-1920, 1080), (1920, -1080)] {
            let err = normalize_virtual_desktop(
                0,
                0,
                VirtualDesktopBounds {
                    left: 0,
                    top: 0,
                    width,
                    height,
                },
            )
            .unwrap_err();
            assert_eq!(err, BoundsError::InvalidDimensions { width, height });
        }
    }

    #[test]
    fn should_restore_cursor_respects_tolerance() {
        assert!(should_restore_cursor((100, 200), (100, 200), 2));
        assert!(should_restore_cursor((100, 200), (102, 198), 2));
        assert!(!should_restore_cursor((100, 200), (103, 200), 2));
        assert!(!should_restore_cursor((100, 200), (100, 197), 2));
        assert!(should_restore_cursor((-500, -300), (-500, -300), 0));
        assert!(!should_restore_cursor((-500, -300), (-499, -300), 0));
    }
}
