#![forbid(unsafe_code)]
//! Pure position-picker outcome and overlay label helpers (zero Win32, zero hooks).

use super::coords::{MonitorTarget, virtual_to_target};
use super::model::MonitorInfo;

/// Outcome of the visual position picker overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerOutcome {
    Picked {
        x: i32,
        y: i32,
        target: Option<MonitorTarget>,
    },
    Cancelled,
}

/// Converts a confirmed virtual-desktop click `(x, y)` into a [`PickerOutcome`],
/// preserving both raw virtual-desktop pixels and monitor-relative [`MonitorTarget`]
/// when the point lies on a known monitor.
pub fn confirm_pick(x: i32, y: i32, monitors: &[MonitorInfo]) -> PickerOutcome {
    let target = virtual_to_target(x, y, monitors).ok();
    PickerOutcome::Picked { x, y, target }
}

/// Formats the plain-language instruction and coordinate readout for the picker overlay.
pub fn format_picker_overlay_label(x: i32, y: i32) -> String {
    format!("Select click position — Click to confirm · Esc to cancel | X: {x} · Y: {y}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::model::{DEFAULT_DPI, MonitorId, MonitorRect};

    fn mon(id: &str, left: i32, top: i32, width: i32, height: i32) -> MonitorInfo {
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
            dpi_x: DEFAULT_DPI,
            dpi_y: DEFAULT_DPI,
        }
    }

    #[test]
    fn confirm_pick_captures_primary_and_negative_monitor_targets() {
        let monitors = vec![
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080),
            mon("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080),
        ];

        assert_eq!(
            confirm_pick(100, 200, &monitors),
            PickerOutcome::Picked {
                x: 100,
                y: 200,
                target: Some(MonitorTarget {
                    monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                    rel_x: 100,
                    rel_y: 200,
                }),
            }
        );
        assert_eq!(
            confirm_pick(-500, 300, &monitors),
            PickerOutcome::Picked {
                x: -500,
                y: 300,
                target: Some(MonitorTarget {
                    monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string()),
                    rel_x: 1420,
                    rel_y: 300,
                }),
            }
        );
    }

    #[test]
    fn confirm_pick_outside_all_monitors_keeps_raw_coords() {
        let monitors = vec![mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080)];
        assert_eq!(
            confirm_pick(5000, -200, &monitors),
            PickerOutcome::Picked {
                x: 5000,
                y: -200,
                target: None,
            }
        );
    }

    #[test]
    fn overlay_label_includes_instructions_and_coordinates() {
        let label = format_picker_overlay_label(-500, 300);
        assert!(label.contains("Click to confirm"));
        assert!(label.contains("Esc to cancel"));
        assert!(label.contains("-500"));
        assert!(label.contains("300"));
    }
}
