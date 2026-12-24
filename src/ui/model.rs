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
}
