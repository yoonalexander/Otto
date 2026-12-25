#![forbid(unsafe_code)]
//! Pure, headless data model for the P3-0 native Win32 GUI spike.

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
                bg_rgb: 0x00F0_F0F0,
                fg_rgb: 0x0018_1818,
                control_bg_rgb: 0x00FF_FFFF,
                accent_rgb: 0x00D4_7800,
            },
            ThemeMode::Dark => ThemePalette {
                bg_rgb: 0x0024_2424,
                fg_rgb: 0x00F0_F0F0,
                control_bg_rgb: 0x0033_3333,
                accent_rgb: 0x00FF_B050,
            },
        }
    }
}

/// Win32 COLORREF (`0x00BBGGRR`) palette for a [`ThemeMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg_rgb: u32,
    pub fg_rgb: u32,
    pub control_bg_rgb: u32,
    pub accent_rgb: u32,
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
}
