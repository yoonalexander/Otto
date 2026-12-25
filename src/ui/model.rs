#![forbid(unsafe_code)]
//! Pure, headless data model for the P3-0 native Win32 GUI spike.

use crate::display::{PixelCondition, TargetWindowRule};

pub const SAMPLE_PROFILES: [&str; 3] = ["Default", "Work routine", "Testing"];
pub const SAMPLE_MODES: [&str; 3] = ["Interval", "Sequence", "Schedule"];

pub const SAMPLE_ACTIONS: [&str; 10] = [
    "1. Space (every 10s)",
    "2. Left click (every 15s)",
    "3. Ctrl+C (every 20s)",
    "4. Enter (every 25s)",
    "5. Right click at current (every 30s)",
    "6. F5 (every 35s)",
    "7. Tab (every 40s)",
    "8. Left Shift hold 0.5s (every 45s)",
    "9. Numpad 0 (every 50s)",
    "10. Middle click (every 60s)",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpikeStatus {
    Idle,
    Running,
    Paused,
}

impl SpikeStatus {
    pub const fn label(self) -> &'static str {
        match self {
            SpikeStatus::Idle => "Status: Idle (spike — no input sent)",
            SpikeStatus::Running => "Status: Running (simulated)",
            SpikeStatus::Paused => "Status: Paused (simulated)",
        }
    }

    pub const fn log_entry(self) -> &'static str {
        match self {
            SpikeStatus::Idle => "Stopped (simulated — no real input dispatched).",
            SpikeStatus::Running => "Started (simulated — no real input dispatched).",
            SpikeStatus::Paused => "Paused (simulated — no real input dispatched).",
        }
    }
}

/// UI theme selection. Status indicators always include text labels so Otto never relies
/// on color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    pub const fn toggle(self) -> Self {
        match self {
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
        }
    }

    pub const fn palette(self) -> ThemePalette {
        match self {
            ThemeMode::Light => ThemePalette {
                sidebar_bg_rgb: 0x00F6_F4F4,
                bg_rgb: 0x00FF_FFFF,
                control_bg_rgb: 0x00F2_EFEF,
                fg_rgb: 0x001B_1818,
                muted_fg_rgb: 0x0072_6868,
                border_rgb: 0x00E2_DCDC,
                accent_rgb: 0x0019_7AC8,
            },
            ThemeMode::Dark => ThemePalette {
                sidebar_bg_rgb: 0x0016_1414,
                bg_rgb: 0x001F_1B1B,
                control_bg_rgb: 0x002B_2525,
                fg_rgb: 0x00F5_F0F0,
                muted_fg_rgb: 0x00A6_9A9A,
                border_rgb: 0x0038_3030,
                accent_rgb: 0x004B_A5E5,
            },
        }
    }
}

/// Win32 COLORREF (`0x00BBGGRR`) palette for a [`ThemeMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub sidebar_bg_rgb: u32,
    pub bg_rgb: u32,
    pub control_bg_rgb: u32,
    pub fg_rgb: u32,
    pub muted_fg_rgb: u32,
    pub border_rgb: u32,
    pub accent_rgb: u32,
}

/// Formats the always-visible sidebar badge for the active pixel color condition.
pub fn format_pixel_condition_badge(cond: Option<&PixelCondition>) -> String {
    match cond {
        None => "Pixel Color: Off".to_string(),
        Some(c) => format!(
            "\u{25CF} ({}, {}) {} {} \u{00B1}{}",
            c.x,
            c.y,
            c.mode.symbol(),
            c.color.to_hex(),
            c.tolerance
        ),
    }
}

/// Formats the always-visible sidebar badge for the active target-window focus rule.
pub fn format_target_app_badge(rule: Option<&TargetWindowRule>) -> String {
    let Some(r) = rule.filter(|r| !r.is_unrestricted()) else {
        return "Target App: Any window".to_string();
    };
    let proc_part = r
        .process_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title_part = r
        .title_contains
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let policy = r.on_focus_loss.label();
    match (proc_part, title_part) {
        (Some(p), Some(t)) => format!("\u{25CF} {p} / \"{t}\" ({policy})"),
        (Some(p), None) => format!("\u{25CF} {p} ({policy})"),
        (None, Some(t)) => format!("\u{25CF} \"{t}\" ({policy})"),
        (None, None) => "Target App: Any window".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_spike_data_and_status_labels() {
        assert_eq!(SAMPLE_PROFILES.len(), 3);
        assert_eq!(SAMPLE_MODES.len(), 3);
        assert_eq!(SAMPLE_ACTIONS.len(), 10);
        assert!(SpikeStatus::Idle.label().contains("Idle"));
        assert!(SpikeStatus::Running.label().contains("Running"));
        assert!(SpikeStatus::Paused.label().contains("Paused"));
        assert!(SpikeStatus::Running.log_entry().contains("no real input"));
    }

    #[test]
    fn theme_mode_toggle_and_distinct_palettes() {
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.label(), "Light");
        assert_eq!(ThemeMode::Dark.label(), "Dark");
        assert_ne!(ThemeMode::Light.palette(), ThemeMode::Dark.palette());
    }

    #[test]
    fn pixel_and_target_app_badges_reflect_active_state() {
        use crate::display::{ColorMatchMode, FocusLossPolicy, RgbColor};

        assert_eq!(format_pixel_condition_badge(None), "Pixel Color: Off");
        let cond = PixelCondition {
            x: 100,
            y: 200,
            color: RgbColor::new(0xFF, 0x80, 0x00),
            tolerance: 10,
            mode: ColorMatchMode::Equals,
        };
        let px_badge = format_pixel_condition_badge(Some(&cond));
        assert!(px_badge.starts_with('\u{25CF}'));
        assert!(px_badge.contains("#FF8000"));
        assert!(px_badge.contains("\u{00B1}10"));

        assert_eq!(format_target_app_badge(None), "Target App: Any window");
        assert_eq!(
            format_target_app_badge(Some(&TargetWindowRule::default())),
            "Target App: Any window"
        );
        let rule = TargetWindowRule {
            title_contains: None,
            process_name: Some("notepad.exe".to_string()),
            on_focus_loss: FocusLossPolicy::Pause,
        };
        let ta_badge = format_target_app_badge(Some(&rule));
        assert!(ta_badge.starts_with('\u{25CF}'));
        assert!(ta_badge.contains("notepad.exe"));
        assert!(ta_badge.contains("Pause"));
    }
}
