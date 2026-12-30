#![forbid(unsafe_code)]
//! Pure, hook-free target-window focus matching model.
//!
//! Used to optionally restrict automation dispatch to a specific foreground window
//! (by title substring and/or executable basename) without installing any global
//! keyboard or mouse hooks.

use std::sync::Mutex;

use super::coords::CoordinateError;
use super::model::{MonitorId, MonitorRect};

/// Action taken when the configured target window is not focused before dispatch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FocusLossPolicy {
    /// Skip this dispatch silently until the target window regains focus.
    #[default]
    Skip,
    /// Pause automation safely (releasing held inputs).
    Pause,
    /// Stop automation cleanly (releasing held inputs).
    Stop,
}

impl FocusLossPolicy {
    pub const ALL: [Self; 3] = [Self::Skip, Self::Pause, Self::Stop];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Skip => "Skip",
            Self::Pause => "Pause",
            Self::Stop => "Stop",
        }
    }
}

/// Snapshot of the currently active foreground window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundWindowInfo {
    pub title: String,
    pub process_name: Option<String>,
    pub rect: MonitorRect,
}

/// Optional rule restricting automation to a matching foreground window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetWindowRule {
    pub title_contains: Option<String>,
    pub process_name: Option<String>,
    pub on_focus_loss: FocusLossPolicy,
    /// When `true`, stop automation cleanly if no visible top-level window matches this rule.
    pub stop_on_close: bool,
}

impl TargetWindowRule {
    /// Returns `true` when neither `title_contains` nor `process_name` is configured.
    pub fn is_unrestricted(&self) -> bool {
        let no_title = self
            .title_contains
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty);
        let no_proc = self
            .process_name
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty);
        no_title && no_proc
    }

    /// Evaluates whether `info` satisfies this rule.
    ///
    /// - Unrestricted rules always return `true`.
    /// - `title_contains` performs a case-insensitive substring match against `info.title`.
    /// - `process_name` performs a case-insensitive exact match against the executable
    ///   basename of `info.process_name`.
    /// - When both are configured, both must match.
    pub fn matches(&self, info: &ForegroundWindowInfo) -> bool {
        if let Some(needle) = self
            .title_contains
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !info
                .title
                .to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase())
        {
            return false;
        }

        if let Some(expected_proc) = self
            .process_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let Some(actual_proc) = info.process_name.as_deref().map(basename) else {
                return false;
            };
            if !actual_proc.eq_ignore_ascii_case(basename(expected_proc)) {
                return false;
            }
        }

        true
    }
}

/// Converts a window-relative physical pixel offset `(rel_x, rel_y)` into virtual-desktop
/// coordinates using checked `i64` arithmetic. Rejects offsets outside `[0, width) x [0, height)`.
pub fn window_to_virtual(
    window_rect: MonitorRect,
    rel_x: i32,
    rel_y: i32,
) -> Result<(i32, i32), CoordinateError> {
    if window_rect.width <= 0
        || window_rect.height <= 0
        || rel_x < 0
        || rel_y < 0
        || rel_x >= window_rect.width
        || rel_y >= window_rect.height
    {
        return Err(CoordinateError::OutOfBounds {
            monitor_id: MonitorId("window".to_string()),
            x: rel_x,
            y: rel_y,
            bounds: window_rect,
        });
    }
    let vx = i64::from(window_rect.left) + i64::from(rel_x);
    let vy = i64::from(window_rect.top) + i64::from(rel_y);
    let x = i32::try_from(vx).map_err(|_| CoordinateError::OutOfBounds {
        monitor_id: MonitorId("window".to_string()),
        x: rel_x,
        y: rel_y,
        bounds: window_rect,
    })?;
    let y = i32::try_from(vy).map_err(|_| CoordinateError::OutOfBounds {
        monitor_id: MonitorId("window".to_string()),
        x: rel_x,
        y: rel_y,
        bounds: window_rect,
    })?;
    Ok((x, y))
}

/// Converts virtual-desktop coordinates `(x, y)` into window-relative physical pixels.
/// Rejects coordinates outside `window_rect`.
pub fn virtual_to_window(
    window_rect: MonitorRect,
    x: i32,
    y: i32,
) -> Result<(i32, i32), CoordinateError> {
    if !window_rect.contains(x, y) {
        return Err(CoordinateError::OutOfBounds {
            monitor_id: MonitorId("window".to_string()),
            x,
            y,
            bounds: window_rect,
        });
    }
    let rel_x = i32::try_from(i64::from(x) - i64::from(window_rect.left)).map_err(|_| {
        CoordinateError::OutOfBounds {
            monitor_id: MonitorId("window".to_string()),
            x,
            y,
            bounds: window_rect,
        }
    })?;
    let rel_y = i32::try_from(i64::from(y) - i64::from(window_rect.top)).map_err(|_| {
        CoordinateError::OutOfBounds {
            monitor_id: MonitorId("window".to_string()),
            x,
            y,
            bounds: window_rect,
        }
    })?;
    Ok((rel_x, rel_y))
}

fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Hook-free provider that inspects the current foreground window on demand.
pub trait ForegroundProvider: Send + Sync {
    fn foreground(&self) -> Option<ForegroundWindowInfo>;

    /// Hook-free check returning whether any visible top-level window matching `rule`
    /// is currently open (`Some(true)`), none exist (`Some(false)`), or unknown (`None`).
    fn is_rule_window_open(&self, _rule: &TargetWindowRule) -> Option<bool> {
        None
    }
}

/// Deterministic in-memory [`ForegroundProvider`] for headless tests.
#[derive(Debug, Default)]
pub struct MockForegroundProvider {
    current: Mutex<Option<ForegroundWindowInfo>>,
    window_open: Mutex<Option<bool>>,
}

impl MockForegroundProvider {
    pub fn new(initial: Option<ForegroundWindowInfo>) -> Self {
        Self {
            current: Mutex::new(initial),
            window_open: Mutex::new(None),
        }
    }

    pub fn set(&self, info: Option<ForegroundWindowInfo>) {
        if let Ok(mut guard) = self.current.lock() {
            *guard = info;
        }
    }

    pub fn set_window_open(&self, open: Option<bool>) {
        if let Ok(mut guard) = self.window_open.lock() {
            *guard = open;
        }
    }
}

impl ForegroundProvider for MockForegroundProvider {
    fn foreground(&self) -> Option<ForegroundWindowInfo> {
        self.current.lock().ok().and_then(|g| g.clone())
    }

    fn is_rule_window_open(&self, _rule: &TargetWindowRule) -> Option<bool> {
        self.window_open.lock().ok().and_then(|g| *g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(title: &str, process: Option<&str>) -> ForegroundWindowInfo {
        ForegroundWindowInfo {
            title: title.to_string(),
            process_name: process.map(str::to_string),
            rect: MonitorRect {
                left: 0,
                top: 0,
                width: 800,
                height: 600,
            },
        }
    }

    #[test]
    fn unrestricted_rule_matches_everything() {
        let rule = TargetWindowRule {
            title_contains: Some("   ".to_string()),
            process_name: None,
            on_focus_loss: FocusLossPolicy::Skip,
            stop_on_close: false,
        };
        assert!(rule.is_unrestricted());
        assert!(rule.matches(&sample("Anything", None)));
        assert!(rule.matches(&sample("Notepad", Some("notepad.exe"))));
    }

    #[test]
    fn title_contains_is_case_insensitive_substring() {
        let rule = TargetWindowRule {
            title_contains: Some("unsigned - note".to_string()),
            process_name: None,
            on_focus_loss: FocusLossPolicy::Pause,
            stop_on_close: false,
        };
        assert!(!rule.is_unrestricted());
        assert!(rule.matches(&sample("My Unsigned - Notepad", Some("notepad.exe"))));
        assert!(!rule.matches(&sample("Calculator", Some("calc.exe"))));
    }

    #[test]
    fn process_name_is_case_insensitive_exact_match() {
        let rule = TargetWindowRule {
            title_contains: None,
            process_name: Some("Notepad.exe".to_string()),
            on_focus_loss: FocusLossPolicy::Stop,
            stop_on_close: false,
        };
        assert!(rule.matches(&sample("Untitled", Some("notepad.exe"))));
        assert!(rule.matches(&sample("Untitled", Some("C:\\Windows\\notepad.exe"))));
        assert!(!rule.matches(&sample("Untitled", Some("code.exe"))));
        assert!(!rule.matches(&sample("Untitled", None)));
    }

    #[test]
    fn combined_rule_requires_both_title_and_process() {
        let rule = TargetWindowRule {
            title_contains: Some("report".to_string()),
            process_name: Some("notepad.exe".to_string()),
            on_focus_loss: FocusLossPolicy::Skip,
            stop_on_close: false,
        };
        assert!(rule.matches(&sample("Q4 Report - Notepad", Some("notepad.exe"))));
        assert!(!rule.matches(&sample("Q4 Report - Word", Some("winword.exe"))));
        assert!(!rule.matches(&sample("Scratchpad - Notepad", Some("notepad.exe"))));
    }

    #[test]
    fn mock_foreground_provider_updates_dynamically() {
        let provider = MockForegroundProvider::new(None);
        assert!(provider.foreground().is_none());

        let info = sample("Editor", Some("notepad.exe"));
        provider.set(Some(info.clone()));
        assert_eq!(provider.foreground(), Some(info));

        provider.set(None);
        assert!(provider.foreground().is_none());
    }

    #[test]
    fn window_relative_coordinate_round_trip_and_bounds() {
        let pos_win = MonitorRect {
            left: 100,
            top: 200,
            width: 800,
            height: 600,
        };
        let (vx, vy) = window_to_virtual(pos_win, 50, 75).unwrap();
        assert_eq!((vx, vy), (150, 275));
        assert_eq!(virtual_to_window(pos_win, vx, vy).unwrap(), (50, 75));

        // Negative-origin monitor window.
        let neg_win = MonitorRect {
            left: -1920,
            top: -120,
            width: 1280,
            height: 720,
        };
        let (nvx, nvy) = window_to_virtual(neg_win, 100, 120).unwrap();
        assert_eq!((nvx, nvy), (-1820, 0));
        assert_eq!(virtual_to_window(neg_win, nvx, nvy).unwrap(), (100, 120));

        // Out-of-bounds rejected.
        assert!(window_to_virtual(pos_win, -1, 0).is_err());
        assert!(window_to_virtual(pos_win, 800, 0).is_err());
        assert!(window_to_virtual(pos_win, 0, 600).is_err());
        assert!(virtual_to_window(pos_win, 99, 200).is_err());
        assert!(virtual_to_window(pos_win, 900, 200).is_err());
    }
}
