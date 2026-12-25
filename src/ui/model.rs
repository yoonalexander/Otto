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

/// Converts 8-bit `(r, g, b)` channels to a Win32 `COLORREF` (`0x00BBGGRR`).
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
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
                sidebar_bg_rgb: rgb(0xF3, 0xF3, 0xF6),
                bg_rgb: rgb(0xFA, 0xFA, 0xFC),
                card_bg_rgb: rgb(0xFF, 0xFF, 0xFF),
                control_bg_rgb: rgb(0xF2, 0xF2, 0xF6),
                control_hover_rgb: rgb(0xE8, 0xE8, 0xEF),
                control_pressed_rgb: rgb(0xDD, 0xDD, 0xE6),
                fg_rgb: rgb(0x17, 0x17, 0x1C),
                muted_fg_rgb: rgb(0x63, 0x63, 0x74),
                disabled_fg_rgb: rgb(0xA2, 0xA2, 0xB0),
                border_rgb: rgb(0xDF, 0xDF, 0xE8),
                border_subtle_rgb: rgb(0xEC, 0xEC, 0xF2),
                accent_rgb: rgb(0xC8, 0x7A, 0x19),
                accent_hover_rgb: rgb(0xD9, 0x88, 0x22),
                accent_pressed_rgb: rgb(0xAC, 0x66, 0x10),
                accent_fg_rgb: rgb(0xFF, 0xFF, 0xFF),
                accent_subtle_rgb: rgb(0xFD, 0xF4, 0xE7),
                danger_bg_rgb: rgb(0xFD, 0xF0, 0xF2),
                danger_hover_rgb: rgb(0xFC, 0xE2, 0xE6),
                danger_pressed_rgb: rgb(0xF8, 0xCF, 0xD5),
                danger_fg_rgb: rgb(0xB8, 0x29, 0x3A),
                danger_border_rgb: rgb(0xF0, 0xB9, 0xC1),
                success_dot_rgb: rgb(0x16, 0xA3, 0x64),
                warn_dot_rgb: rgb(0xC8, 0x7A, 0x19),
                error_dot_rgb: rgb(0xDC, 0x26, 0x38),
                idle_dot_rgb: rgb(0x8E, 0x8E, 0x9E),
            },
            ThemeMode::Dark => ThemePalette {
                sidebar_bg_rgb: rgb(0x13, 0x13, 0x17),
                bg_rgb: rgb(0x19, 0x19, 0x1F),
                card_bg_rgb: rgb(0x20, 0x20, 0x28),
                control_bg_rgb: rgb(0x27, 0x27, 0x32),
                control_hover_rgb: rgb(0x31, 0x31, 0x3F),
                control_pressed_rgb: rgb(0x3C, 0x3C, 0x4D),
                fg_rgb: rgb(0xF3, 0xF3, 0xF7),
                muted_fg_rgb: rgb(0x94, 0x94, 0xA6),
                disabled_fg_rgb: rgb(0x5A, 0x5A, 0x6B),
                border_rgb: rgb(0x2F, 0x2F, 0x3C),
                border_subtle_rgb: rgb(0x27, 0x27, 0x32),
                accent_rgb: rgb(0xE5, 0xA5, 0x4B),
                accent_hover_rgb: rgb(0xF0, 0xB4, 0x5C),
                accent_pressed_rgb: rgb(0xCC, 0x8D, 0x34),
                accent_fg_rgb: rgb(0x16, 0x13, 0x0E),
                accent_subtle_rgb: rgb(0x2C, 0x25, 0x1D),
                danger_bg_rgb: rgb(0x34, 0x1F, 0x24),
                danger_hover_rgb: rgb(0x46, 0x26, 0x2D),
                danger_pressed_rgb: rgb(0x57, 0x2D, 0x36),
                danger_fg_rgb: rgb(0xF2, 0x8B, 0x96),
                danger_border_rgb: rgb(0x5A, 0x2F, 0x38),
                success_dot_rgb: rgb(0x3D, 0xD6, 0x8C),
                warn_dot_rgb: rgb(0xE5, 0xA5, 0x4B),
                error_dot_rgb: rgb(0xF2, 0x6D, 0x7D),
                idle_dot_rgb: rgb(0x7A, 0x7A, 0x8C),
            },
        }
    }
}

/// Win32 COLORREF (`0x00BBGGRR`) palette for a [`ThemeMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub sidebar_bg_rgb: u32,
    pub bg_rgb: u32,
    pub card_bg_rgb: u32,
    pub control_bg_rgb: u32,
    pub control_hover_rgb: u32,
    pub control_pressed_rgb: u32,
    pub fg_rgb: u32,
    pub muted_fg_rgb: u32,
    pub disabled_fg_rgb: u32,
    pub border_rgb: u32,
    pub border_subtle_rgb: u32,
    pub accent_rgb: u32,
    pub accent_hover_rgb: u32,
    pub accent_pressed_rgb: u32,
    pub accent_fg_rgb: u32,
    pub accent_subtle_rgb: u32,
    pub danger_bg_rgb: u32,
    pub danger_hover_rgb: u32,
    pub danger_pressed_rgb: u32,
    pub danger_fg_rgb: u32,
    pub danger_border_rgb: u32,
    pub success_dot_rgb: u32,
    pub warn_dot_rgb: u32,
    pub error_dot_rgb: u32,
    pub idle_dot_rgb: u32,
}

/// Structured view of a formatted action row string for owner-drawn list rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedActionRow<'a> {
    pub enabled: bool,
    pub primary: &'a str,
    pub meta: Option<&'a str>,
}

/// Splits a formatted action string such as `"[ON] 1. Space (every 10s, hold 200ms)"`
/// into enabled state, primary label, and trailing parenthesized timing/trigger metadata.
pub fn parse_action_row(row: &str) -> ParsedActionRow<'_> {
    let (enabled, rest) = if let Some(s) = row.strip_prefix("[ON]") {
        (true, s.trim_start())
    } else if let Some(s) = row.strip_prefix("[OFF]") {
        (false, s.trim_start())
    } else {
        (true, row.trim())
    };

    if let Some(without_close) = rest.strip_suffix(')')
        && let Some(open_idx) = without_close.rfind(" (")
    {
        let primary = without_close[..open_idx].trim_end();
        let meta = without_close[open_idx + 2..].trim();
        if !primary.is_empty() && !meta.is_empty() {
            return ParsedActionRow {
                enabled,
                primary,
                meta: Some(meta),
            };
        }
    }

    ParsedActionRow {
        enabled,
        primary: rest,
        meta: None,
    }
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

    #[test]
    fn rgb_helper_packs_win32_bgr_colorref() {
        assert_eq!(rgb(0xE5, 0xA5, 0x4B), 0x004B_A5E5);
        assert_eq!(rgb(0xFF, 0x00, 0x10), 0x0010_00FF);
    }

    #[test]
    fn parse_action_row_splits_status_primary_and_metadata() {
        let on_row = parse_action_row("[ON] 1. Space (every 10s)");
        assert_eq!(
            on_row,
            ParsedActionRow {
                enabled: true,
                primary: "1. Space",
                meta: Some("every 10s"),
            }
        );

        let off_mouse =
            parse_action_row("[OFF] 2. Left click at (-500, 300) (every 15s, hold 200ms)");
        assert_eq!(
            off_mouse,
            ParsedActionRow {
                enabled: false,
                primary: "2. Left click at (-500, 300)",
                meta: Some("every 15s, hold 200ms"),
            }
        );

        let plain = parse_action_row("[ON] 3. Custom label");
        assert_eq!(
            plain,
            ParsedActionRow {
                enabled: true,
                primary: "3. Custom label",
                meta: None,
            }
        );
    }
}
