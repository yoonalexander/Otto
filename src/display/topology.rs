#![forbid(unsafe_code)]
//! Pure display topology change validation.
//!
//! Never redirects a missing or out-of-bounds target to another monitor; reports the
//! affected target indices and errors so the caller can stop automation safely.

use super::coords::{CoordinateError, MonitorTarget, revalidate_targets};
use super::model::DisplayProvider;

/// Outcome of validating saved [`MonitorTarget`]s against the active display topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopologyStatus {
    /// Every target lies within its matching connected monitor.
    Valid,
    /// One or more targets are disconnected or out of bounds.
    Invalid {
        invalid_targets: Vec<(usize, CoordinateError)>,
    },
    /// The platform display provider failed to enumerate monitors.
    QueryFailed { detail: String },
}

/// Stateless helper that validates targets against a [`DisplayProvider`].
pub struct TopologyGuard;

impl TopologyGuard {
    pub fn validate_targets(
        provider: &dyn DisplayProvider,
        targets: &[MonitorTarget],
    ) -> TopologyStatus {
        let monitors = match provider.monitors() {
            Ok(list) => list,
            Err(err) => {
                return TopologyStatus::QueryFailed {
                    detail: err.to_string(),
                };
            }
        };

        let invalid_targets = revalidate_targets(targets, &monitors);
        if invalid_targets.is_empty() {
            TopologyStatus::Valid
        } else {
            TopologyStatus::Invalid { invalid_targets }
        }
    }

    /// Formats a plain-language warning for invalid or failed topology checks.
    pub fn format_topology_warning(status: &TopologyStatus) -> Option<String> {
        match status {
            TopologyStatus::Valid => None,
            TopologyStatus::Invalid { invalid_targets } => {
                let first = &invalid_targets[0];
                Some(format!(
                    "Display configuration changed: {} target(s) invalid (first: target {} — {}). \
                     Stopping automation for safety.",
                    invalid_targets.len(),
                    first.0 + 1,
                    first.1
                ))
            }
            TopologyStatus::QueryFailed { detail } => Some(format!(
                "Display configuration changed and monitors could not be queried ({detail}). \
                 Stopping automation for safety."
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::model::{
        DEFAULT_DPI, DisplayError, MockDisplayProvider, MonitorId, MonitorInfo, MonitorRect,
    };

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
    fn valid_targets_return_valid_with_no_warning() {
        let provider = MockDisplayProvider::new(vec![
            mon("\\\\.\\DISPLAY1", 0, 0, 1920, 1080),
            mon("\\\\.\\DISPLAY2", -1920, 0, 1920, 1080),
        ]);
        let targets = [
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                rel_x: 100,
                rel_y: 200,
            },
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string()),
                rel_x: 50,
                rel_y: 50,
            },
        ];
        let status = TopologyGuard::validate_targets(&provider, &targets);
        assert_eq!(status, TopologyStatus::Valid);
        assert_eq!(TopologyGuard::format_topology_warning(&status), None);
    }

    #[test]
    fn disconnected_and_shrunk_monitors_return_invalid_with_warning() {
        let provider = MockDisplayProvider::new(vec![mon("\\\\.\\DISPLAY1", 0, 0, 1280, 720)]);
        let targets = [
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string()),
                rel_x: 10,
                rel_y: 10,
            },
            MonitorTarget {
                monitor_id: MonitorId("\\\\.\\DISPLAY1".to_string()),
                rel_x: 1600,
                rel_y: 900,
            },
        ];
        let status = TopologyGuard::validate_targets(&provider, &targets);
        match &status {
            TopologyStatus::Invalid { invalid_targets } => {
                assert_eq!(invalid_targets.len(), 2);
                assert!(matches!(
                    invalid_targets[0].1,
                    CoordinateError::MonitorNotFound { .. }
                ));
                assert!(matches!(
                    invalid_targets[1].1,
                    CoordinateError::OutOfBounds { .. }
                ));
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
        assert!(
            TopologyGuard::format_topology_warning(&status)
                .unwrap()
                .contains("2 target(s) invalid")
        );
    }

    #[test]
    fn provider_failure_returns_query_failed_with_warning() {
        let provider = MockDisplayProvider::failing(DisplayError::EnumerationFailed {
            detail: "driver reset".to_string(),
        });
        let status = TopologyGuard::validate_targets(&provider, &[]);
        assert!(matches!(status, TopologyStatus::QueryFailed { .. }));
        assert!(
            TopologyGuard::format_topology_warning(&status)
                .unwrap()
                .contains("driver reset")
        );
    }
}
