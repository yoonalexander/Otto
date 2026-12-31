#![forbid(unsafe_code)]
//! Thin, GUI-independent application controller and state snapshot.
//!
//! Bridges the UI (`src/ui/`) and the engine thread (`src/automation/`), validating
//! hotkey conflicts before starting any run and recording bounded in-memory logs.

use std::fmt;
pub mod history;

use std::sync::Arc;
use std::time::{Duration, Instant};

use history::EditHistory;

use crate::automation::control::{Control, ControlError, Phase};
use crate::automation::engine::{
    ActionTarget, EngineEvent, EngineHandle, IntervalAction, IntervalPlan, RunPlan, ShutdownResult,
    validate_triggers,
};
pub use crate::automation::engine::{
    ActionTrigger, DEFAULT_CLICK_SPACING, ExecutionOptions, MAX_CLICKS, WallClock,
};
use crate::display::{
    DisplayProvider, ForegroundProvider, MonitorTarget, PixelCondition, ScreenColorProvider,
    TargetWindowRule, TopologyGuard, TopologyStatus,
};
use crate::hotkeys::conflict::{
    ControlHotkeyRole, HotkeyBinding, HotkeyConflict, validate_actions_against_hotkeys,
    validate_hotkey_bindings,
};
use crate::input::key::{Key, KeyChord, Modifier};
use crate::input::keyboard::KeyboardAction;
use crate::input::mouse::{
    DEFAULT_DRAG_DURATION_MS, DEFAULT_DRAG_STEPS, MAX_DRAG_DURATION_MS, MAX_DRAG_STEPS,
    MouseAction, MouseButton, MouseEvent, MousePosition, MouseSink,
};
use crate::input::sink::{DispatchError, InputSink, TextSink};
use crate::logging::{ActivityLog, LogEntry};
use crate::profiles::{
    AppSettings, LoadOutcome, ProfileError, ProfileId, ProfileStore, StorageError, StorageLocation,
    export_profile_json, export_profile_to_path, import_profile_from_path, import_profile_json,
    load_store, save_atomic,
};
use crate::scheduler::clock::Clock;
pub use crate::scheduler::schedule::{
    LocalDateTime, SchedulePlan, ScheduleRecurrence, format_weekday_mask,
    parse_schedule_times_list, parse_weekday_mask,
};
pub use crate::scheduler::sequence::SequenceRepeat;
use crate::scheduler::sequence::{SequencePlan, SequenceStep};

/// Active execution mode for [`AppController`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RunMode {
    #[default]
    Interval,
    Sequence,
    Scheduled,
}

struct FallbackWallClock;

impl WallClock for FallbackWallClock {
    fn local_now(&self) -> LocalDateTime {
        LocalDateTime::new(2026, 1, 1, 0, 0, 0).expect("valid constant date")
    }
}

fn default_schedule_plan() -> SchedulePlan {
    SchedulePlan {
        recurrence: ScheduleRecurrence::Daily {
            hour: 9,
            minute: 0,
            second: 0,
        },
        enabled: true,
        extra_times: Vec::new(),
    }
}

/// System power or session state notification delivered by Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemPowerEvent {
    Suspend,
    Resume,
    SessionLock,
    SessionUnlock,
}

/// Low-overhead runtime execution statistics (never claims target-app processing).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutionStats {
    /// Count of actions accepted by the OS input sink (does not imply target-app processing).
    pub dispatched_count: u64,
    /// Count of dispatch errors reported by the engine.
    pub error_count: u64,
    /// Plain-language reason for the most recent stop or fault.
    pub last_stop_reason: Option<String>,
    /// Monotonic timestamp when the current run started (if active).
    pub run_started_at: Option<Instant>,
    /// Frozen elapsed duration of the most recent completed/stopped run.
    pub last_elapsed: Duration,
}

impl ExecutionStats {
    /// Current elapsed duration (live while running, frozen after stop).
    pub fn elapsed(&self) -> Duration {
        match self.run_started_at {
            Some(start) => start.elapsed(),
            None => self.last_elapsed,
        }
    }

    /// Compact one-line summary suitable for a low-overhead status bar.
    pub fn format_summary(&self) -> String {
        let secs = self.elapsed().as_secs();
        let mins = secs / 60;
        let rem_secs = secs % 60;
        let reason = self.last_stop_reason.as_deref().unwrap_or("—");
        format!(
            "Dispatched: {} \u{00B7} Errors: {} \u{00B7} Elapsed: {:02}:{:02} \u{00B7} Last stop: {}",
            self.dispatched_count, self.error_count, mins, rem_secs, reason
        )
    }
}

/// Read-only snapshot handed to the UI layer for rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSnapshot {
    pub phase: Phase,
    pub active_run_gen: Option<u64>,
    /// Accessible plain-text status with state indicator (never relies on color alone).
    pub status_text: String,
    pub actions: Vec<String>,
    pub log: Vec<LogEntry>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub stats: ExecutionStats,
}

/// Maximum allowed length (in Unicode scalar values) for a single `TypeText` action.
pub const MAX_TYPE_TEXT_CHARS: usize = 1000;

/// Execution mode for a keyboard action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum KeyActionMode {
    /// Press, optional hold duration, then release.
    #[default]
    Tap,
    /// Press and keep held until a matching `Up` action, Stop, Pause, Fault, or Exit.
    Down,
    /// Release matching held keys (clean no-op if not currently held).
    Up,
}

/// Kind of user-editable automation action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EditableActionKind {
    Keyboard {
        chord: KeyChord,
    },
    KeyDown {
        chord: KeyChord,
    },
    KeyUp {
        chord: KeyChord,
    },
    Mouse {
        button: MouseButton,
        position: MousePosition,
        restore_cursor: bool,
        clicks: u32,
        click_spacing: Duration,
    },
    MouseMove {
        position: MousePosition,
    },
    MouseDrag {
        button: MouseButton,
        start: MousePosition,
        end: MousePosition,
        duration_ms: u64,
        steps: u32,
        restore_cursor: bool,
    },
    Scroll {
        vertical: bool,
        delta: i32,
    },
    TypeText {
        text: String,
    },
}

impl EditableActionKind {
    /// Human-readable short summary of the action target for logs.
    ///
    /// For `TypeText`, only the character count is ever returned — never the text itself.
    pub fn summary(&self) -> String {
        match self {
            EditableActionKind::Keyboard { chord } => chord.to_string(),
            EditableActionKind::KeyDown { chord } => format!("{chord} down"),
            EditableActionKind::KeyUp { chord } => format!("{chord} up"),
            EditableActionKind::Mouse {
                button,
                position,
                clicks,
                ..
            } => {
                if *clicks <= 1 {
                    format!("{button} click at {position}")
                } else {
                    format!("{button} click x{clicks} at {position}")
                }
            }
            EditableActionKind::MouseMove { position } => format!("Move mouse to {position}"),
            EditableActionKind::MouseDrag {
                button,
                start,
                end,
                duration_ms,
                ..
            } => {
                let fmt_pos = |p: &MousePosition| match p {
                    MousePosition::Current => "current".to_string(),
                    MousePosition::Fixed { x, y } => format!("({x},{y})"),
                    MousePosition::Relative { dx, dy } => format!("({dx:+},{dy:+})"),
                };
                format!(
                    "{} drag {} -> {} {duration_ms}ms",
                    button.label(),
                    fmt_pos(start),
                    fmt_pos(end)
                )
            }
            EditableActionKind::Scroll { vertical, delta } => {
                let dir = match (*vertical, *delta >= 0) {
                    (true, true) => "Up",
                    (true, false) => "Down",
                    (false, true) => "Right",
                    (false, false) => "Left",
                };
                format!("Scroll {dir} ({delta})")
            }
            EditableActionKind::TypeText { text } => {
                format!("Type text ({} chars)", text.chars().count())
            }
        }
    }
}

/// Stable, profile-local identifier for an [`EditableAction`].
///
/// Preserved across reordering, insertion, and deletion of sibling actions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActionId(pub String);

impl ActionId {
    /// Creates a placeholder empty ID (normalized to `"action-N"` by [`ensure_unique_action_ids`]).
    pub const fn empty() -> Self {
        Self(String::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Returns the lowest unused `"action-N"` identifier (`N >= 1`) for `actions`.
pub fn next_unused_action_id(actions: &[EditableAction]) -> ActionId {
    let mut n = 1u64;
    loop {
        let candidate = format!("action-{n}");
        if !actions.iter().any(|a| a.id.0 == candidate) {
            return ActionId(candidate);
        }
        n = n.saturating_add(1);
    }
}

/// Deterministically ensures every action in `actions` has a unique, non-empty [`ActionId`].
///
/// Existing unique non-empty IDs are preserved untouched; missing, blank, or duplicate IDs
/// receive the lowest unused `"action-N"` identifier.
pub fn ensure_unique_action_ids(actions: &mut [EditableAction]) {
    let mut seen: Vec<String> = Vec::with_capacity(actions.len());
    let mut needs_id: Vec<usize> = Vec::new();
    for (idx, action) in actions.iter().enumerate() {
        let trimmed = action.id.0.trim();
        if trimmed.is_empty() || seen.iter().any(|s| s == trimmed) {
            needs_id.push(idx);
        } else {
            seen.push(trimmed.to_string());
        }
    }
    let mut n = 1u64;
    for idx in needs_id {
        loop {
            let candidate = format!("action-{n}");
            n = n.saturating_add(1);
            if !seen.iter().any(|s| s == &candidate) {
                actions[idx].id = ActionId(candidate.clone());
                seen.push(candidate);
                break;
            }
        }
    }
}

/// User-editable action entry owned by [`AppController`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EditableAction {
    pub id: ActionId,
    pub enabled: bool,
    pub name: Option<String>,
    pub kind: EditableActionKind,
    pub interval: Duration,
    pub hold: Duration,
    pub trigger: ActionTrigger,
}

impl EditableAction {
    /// Convenience constructor for a keyboard action entry.
    pub const fn keyboard(
        enabled: bool,
        chord: KeyChord,
        interval: Duration,
        hold: Duration,
    ) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::Keyboard { chord },
            interval,
            hold,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for an explicit key-down (hold-until-released) action entry.
    pub const fn key_down(enabled: bool, chord: KeyChord, interval: Duration) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::KeyDown { chord },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for an explicit key-up (release held key) action entry.
    pub const fn key_up(enabled: bool, chord: KeyChord, interval: Duration) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::KeyUp { chord },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for a single mouse click action entry.
    pub const fn mouse(
        enabled: bool,
        button: MouseButton,
        position: MousePosition,
        restore_cursor: bool,
        interval: Duration,
        hold: Duration,
    ) -> Self {
        Self::mouse_multi(
            enabled,
            button,
            position,
            restore_cursor,
            1,
            DEFAULT_CLICK_SPACING,
            interval,
            hold,
        )
    }

    /// Convenience constructor for a multi-click mouse action entry.
    #[allow(clippy::too_many_arguments)]
    pub const fn mouse_multi(
        enabled: bool,
        button: MouseButton,
        position: MousePosition,
        restore_cursor: bool,
        clicks: u32,
        click_spacing: Duration,
        interval: Duration,
        hold: Duration,
    ) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::Mouse {
                button,
                position,
                restore_cursor,
                clicks,
                click_spacing,
            },
            interval,
            hold,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for a mouse drag-and-drop action entry.
    #[allow(clippy::too_many_arguments)]
    pub const fn mouse_drag(
        enabled: bool,
        button: MouseButton,
        start: MousePosition,
        end: MousePosition,
        duration_ms: u64,
        steps: u32,
        restore_cursor: bool,
        interval: Duration,
    ) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::MouseDrag {
                button,
                start,
                end,
                duration_ms,
                steps,
                restore_cursor,
            },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for a move-without-click mouse action entry.
    pub const fn mouse_move(enabled: bool, position: MousePosition, interval: Duration) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::MouseMove { position },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for a privacy-safe Unicode text typing action entry.
    pub fn type_text(enabled: bool, text: impl Into<String>, interval: Duration) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::TypeText { text: text.into() },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Convenience constructor for a mouse scroll action entry.
    pub const fn scroll(enabled: bool, vertical: bool, delta: i32, interval: Duration) -> Self {
        Self {
            id: ActionId::empty(),
            enabled,
            name: None,
            kind: EditableActionKind::Scroll { vertical, delta },
            interval,
            hold: Duration::ZERO,
            trigger: ActionTrigger::Interval,
        }
    }

    /// Sets an explicit [`ActionId`].
    pub fn with_id(mut self, id: ActionId) -> Self {
        self.id = id;
        self
    }

    /// Sets the execution trigger (`Interval`, `Before`, or `After`).
    pub const fn with_trigger(mut self, trigger: ActionTrigger) -> Self {
        self.trigger = trigger;
        self
    }

    /// Sets an optional custom display name (trimmed; empty becomes `None`).
    pub fn with_name(mut self, name: Option<String>) -> Self {
        self.name = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        self
    }

    /// Short human-readable summary of the action target.
    pub fn summary(&self) -> String {
        self.kind.summary()
    }

    /// Converts this entry into a validated [`IntervalAction`].
    pub fn to_interval_action(&self) -> Result<IntervalAction, String> {
        if matches!(self.trigger, ActionTrigger::Interval) && self.interval.is_zero() {
            return Err("Interval must be greater than zero seconds.".to_string());
        }
        let target = match &self.kind {
            EditableActionKind::Keyboard { chord } => {
                let kb = KeyboardAction::with_hold(*chord, self.hold).map_err(|e| e.to_string())?;
                ActionTarget::Keyboard(kb)
            }
            EditableActionKind::KeyDown { chord } => {
                if !self.hold.is_zero() {
                    return Err("Hold duration must be 0 for Key Down actions.".to_string());
                }
                ActionTarget::KeyDown(*chord)
            }
            EditableActionKind::KeyUp { chord } => {
                if !self.hold.is_zero() {
                    return Err("Hold duration must be 0 for Key Up actions.".to_string());
                }
                ActionTarget::KeyUp(*chord)
            }
            EditableActionKind::Mouse {
                button,
                position,
                restore_cursor,
                clicks,
                click_spacing,
            } => {
                if !(1..=MAX_CLICKS).contains(clicks) {
                    return Err(format!("Clicks must be between 1 and {MAX_CLICKS}."));
                }
                let m = MouseAction::with_hold(*button, *position, self.hold, *restore_cursor)
                    .map_err(|e| e.to_string())?;
                if *clicks <= 1 {
                    ActionTarget::Mouse(m)
                } else {
                    ActionTarget::MouseMulti {
                        action: m,
                        clicks: *clicks,
                        click_spacing: *click_spacing,
                    }
                }
            }
            EditableActionKind::MouseMove { position } => ActionTarget::MouseMove {
                position: *position,
            },
            EditableActionKind::MouseDrag {
                button,
                start,
                end,
                duration_ms,
                steps,
                restore_cursor,
            } => {
                if *duration_ms > MAX_DRAG_DURATION_MS {
                    return Err(format!(
                        "Drag duration must be between 0 and {MAX_DRAG_DURATION_MS} ms."
                    ));
                }
                if !(1..=MAX_DRAG_STEPS).contains(steps) {
                    return Err(format!(
                        "Drag steps must be between 1 and {MAX_DRAG_STEPS}."
                    ));
                }
                ActionTarget::MouseDrag {
                    button: *button,
                    start: *start,
                    end: *end,
                    duration_ms: *duration_ms,
                    steps: *steps,
                    restore_cursor: *restore_cursor,
                }
            }
            EditableActionKind::Scroll { vertical, delta } => {
                if *delta == 0 {
                    return Err("Scroll amount must be greater than 0.".to_string());
                }
                ActionTarget::MouseScroll {
                    vertical: *vertical,
                    delta: *delta,
                }
            }
            EditableActionKind::TypeText { text } => {
                let char_count = text.chars().count();
                if char_count == 0 {
                    return Err("Enter text to type.".to_string());
                }
                if char_count > MAX_TYPE_TEXT_CHARS {
                    return Err(format!(
                        "Text length ({char_count} chars) exceeds maximum of {MAX_TYPE_TEXT_CHARS} chars."
                    ));
                }
                ActionTarget::TypeText { text: text.clone() }
            }
        };
        Ok(IntervalAction {
            target,
            interval: self.interval,
            trigger: self.trigger,
        })
    }

    /// Formats the action row with an explicit `[ON]`/`[OFF]` indicator (never color alone).
    pub fn format_row(&self, index: usize) -> String {
        let flag = if self.enabled { "[ON]" } else { "[OFF]" };
        let target = self.kind.summary();
        let timing = match self.trigger {
            ActionTrigger::Interval => format!("every {:?}", self.interval),
            ActionTrigger::OnStart => "on start".to_string(),
            ActionTrigger::OnCompletion => "on completion".to_string(),
            ActionTrigger::AfterElapsed { elapsed_ms } => {
                let (h, m, s, ms) = duration_to_hmsms(Duration::from_millis(elapsed_ms));
                let mut parts = Vec::new();
                if h > 0 {
                    parts.push(format!("{h}h"));
                }
                if m > 0 {
                    parts.push(format!("{m}m"));
                }
                if s > 0 {
                    parts.push(format!("{s}s"));
                }
                if ms > 0 || parts.is_empty() {
                    parts.push(format!("{ms}ms"));
                }
                format!("after {}", parts.join(" "))
            }
            ActionTrigger::Before {
                target_index,
                delay,
            } => {
                if delay.is_zero() {
                    format!("before #{}", target_index + 1)
                } else {
                    format!("before #{}, delay {:?}", target_index + 1, delay)
                }
            }
            ActionTrigger::After {
                target_index,
                delay,
            } => {
                if delay.is_zero() {
                    format!("after #{}", target_index + 1)
                } else {
                    format!("after #{}, delay {:?}", target_index + 1, delay)
                }
            }
            ActionTrigger::Broken {
                deleted_target_1based,
            } => {
                format!(
                    "Broken link: target #{deleted_target_1based} deleted — fix or delete this action"
                )
            }
        };
        let label = match self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => format!("{name} — {target}"),
            None => target,
        };
        if self.hold.is_zero() {
            format!("{flag} {}. {label} ({timing})", index + 1)
        } else {
            format!(
                "{flag} {}. {label} ({timing}, hold {:?})",
                index + 1,
                self.hold
            )
        }
    }
}

/// Parses a strict `HH:MM:SS` 24-hour local time string.
pub fn parse_schedule_time_hms(raw: &str) -> Result<(u8, u8, u8), String> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split(':');
    let (Some(h_s), Some(m_s), Some(s_s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("Time must use HH:MM:SS format (for example 09:30:00).".to_string());
    };
    if h_s.len() != 2 || m_s.len() != 2 || s_s.len() != 2 {
        return Err("Time must use 2-digit HH:MM:SS format (for example 09:30:00).".to_string());
    }
    let hour: u8 = h_s
        .parse()
        .map_err(|_| "Hour must be a number between 00 and 23.".to_string())?;
    let minute: u8 = m_s
        .parse()
        .map_err(|_| "Minute must be a number between 00 and 59.".to_string())?;
    let second: u8 = s_s
        .parse()
        .map_err(|_| "Second must be a number between 00 and 59.".to_string())?;
    if hour > 23 {
        return Err("Hour must be between 00 and 23.".to_string());
    }
    if minute > 59 {
        return Err("Minute must be between 00 and 59.".to_string());
    }
    if second > 59 {
        return Err("Second must be between 00 and 59.".to_string());
    }
    Ok((hour, minute, second))
}

/// Parses a strict `YYYY-MM-DD` Gregorian calendar date string (validating leap years).
pub fn parse_schedule_date_ymd(raw: &str) -> Result<(i32, u8, u8), String> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split('-');
    let (Some(y_s), Some(m_s), Some(d_s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("Date must use YYYY-MM-DD format (for example 2026-12-31).".to_string());
    };
    if y_s.len() != 4 || m_s.len() != 2 || d_s.len() != 2 {
        return Err("Date must use YYYY-MM-DD format (for example 2026-12-31).".to_string());
    }
    let year: i32 = y_s
        .parse()
        .map_err(|_| "Year must be a 4-digit number.".to_string())?;
    let month: u8 = m_s
        .parse()
        .map_err(|_| "Month must be between 01 and 12.".to_string())?;
    let day: u8 = d_s
        .parse()
        .map_err(|_| "Day must be a valid day of the month.".to_string())?;
    let max_day = LocalDateTime::days_in_month(year, month);
    if max_day == 0 {
        return Err("Month must be between 01 and 12.".to_string());
    }
    if day == 0 || day > max_day {
        return Err(format!(
            "Day must be between 01 and {max_day:02} for {year:04}-{month:02}."
        ));
    }
    Ok((year, month, day))
}

/// Parses the Schedule mode UI fields (`0 = Daily`, `1 = Weekdays`, `2 = Once`).
pub fn parse_schedule_plan_fields(
    recurrence_idx: usize,
    time_str: &str,
    date_str: &str,
) -> Result<SchedulePlan, String> {
    parse_schedule_plan_fields_ext(recurrence_idx, time_str, date_str, "")
}

/// Parses Schedule mode UI fields including `3 = Custom` weekday mask and comma-separated
/// multiple daily times (`"09:00:00, 12:30:00, 17:00:00"`).
pub fn parse_schedule_plan_fields_ext(
    recurrence_idx: usize,
    time_str: &str,
    date_str: &str,
    days_str: &str,
) -> Result<SchedulePlan, String> {
    let times = parse_schedule_times_list(time_str)?;
    let (hour, minute, second) = times[0];
    let extra_times = if recurrence_idx == 2 {
        Vec::new()
    } else {
        times[1..].to_vec()
    };
    let recurrence = match recurrence_idx {
        0 => ScheduleRecurrence::Daily {
            hour,
            minute,
            second,
        },
        1 => ScheduleRecurrence::Weekdays {
            hour,
            minute,
            second,
        },
        2 => {
            if times.len() > 1 {
                return Err("Once schedule accepts a single HH:MM:SS time.".to_string());
            }
            let (year, month, day) = parse_schedule_date_ymd(date_str)?;
            let at = LocalDateTime::new(year, month, day, hour, minute, second)
                .map_err(|e| e.to_string())?;
            ScheduleRecurrence::Once { at }
        }
        3 => {
            let weekday_mask = parse_weekday_mask(days_str)?;
            ScheduleRecurrence::CustomDays {
                hour,
                minute,
                second,
                weekday_mask,
            }
        }
        _ => return Err("Select a valid schedule recurrence.".to_string()),
    };
    Ok(SchedulePlan {
        recurrence,
        enabled: true,
        extra_times,
    })
}

/// Parses the Sequence mode repeat UI fields (`0 = Infinite`, `1 = Once`, `2 = Count`).
pub fn parse_sequence_repeat_fields(
    mode_idx: usize,
    count_str: &str,
) -> Result<SequenceRepeat, String> {
    match mode_idx {
        0 => Ok(SequenceRepeat::Infinite),
        1 => Ok(SequenceRepeat::Once),
        2 => {
            let count: u64 = count_str
                .trim()
                .parse()
                .map_err(|_| "Repeat count must be a whole number >= 1.".to_string())?;
            if count == 0 {
                return Err("Repeat count must be at least 1.".to_string());
            }
            Ok(SequenceRepeat::Count(count))
        }
        _ => Err("Select a valid repeat mode.".to_string()),
    }
}

/// Parses the UI `When` selector (`0 = On interval`, `1 = Before #`, `2 = After #`),
/// 1-based target action number, and optional delay in milliseconds.
pub fn parse_trigger_fields(
    mode_idx: usize,
    target_str: &str,
    delay_ms_str: &str,
) -> Result<ActionTrigger, String> {
    match mode_idx {
        0 => Ok(ActionTrigger::Interval),
        1 | 2 => {
            let target_num: usize = target_str
                .trim()
                .parse()
                .map_err(|_| "Target action # must be a positive whole number.".to_string())?;
            if target_num == 0 {
                return Err("Target action # starts at 1.".to_string());
            }
            let delay_trimmed = delay_ms_str.trim();
            let delay_ms: u64 = if delay_trimmed.is_empty() {
                0
            } else {
                delay_trimmed
                    .parse()
                    .map_err(|_| "Delay (ms) must be a whole number (0 or greater).".to_string())?
            };
            let delay = Duration::from_millis(delay_ms);
            if mode_idx == 1 {
                Ok(ActionTrigger::Before {
                    target_index: target_num - 1,
                    delay,
                })
            } else {
                Ok(ActionTrigger::After {
                    target_index: target_num - 1,
                    delay,
                })
            }
        }
        _ => Err("Invalid trigger mode.".to_string()),
    }
}

/// Parses the Run Options strip (`countdown_secs`, `max_exec_str`, `max_dur_secs`,
/// `immediate_first`). Empty strings mean `0` / unlimited.
pub fn parse_execution_options(
    countdown_secs: &str,
    max_exec_str: &str,
    max_dur_secs: &str,
    immediate_first: bool,
) -> Result<ExecutionOptions, String> {
    let cd_trimmed = countdown_secs.trim();
    let start_countdown = if cd_trimmed.is_empty() {
        Duration::ZERO
    } else {
        let secs: f64 = cd_trimmed
            .parse()
            .map_err(|_| "Start countdown must be a valid number of seconds.".to_string())?;
        if !secs.is_finite() || secs < 0.0 {
            return Err("Start countdown must be 0 or greater.".to_string());
        }
        Duration::try_from_secs_f64(secs)
            .map_err(|_| "Start countdown is too large.".to_string())?
    };

    let max_trimmed = max_exec_str.trim();
    let max_executions = if max_trimmed.is_empty() {
        None
    } else {
        let count: u64 = max_trimmed
            .parse()
            .map_err(|_| "Max runs must be a positive whole number.".to_string())?;
        if count == 0 {
            return Err("Max runs must be at least 1 (or leave blank for unlimited).".to_string());
        }
        Some(count)
    };

    let dur_trimmed = max_dur_secs.trim();
    let max_duration = if dur_trimmed.is_empty() {
        None
    } else {
        let secs: f64 = dur_trimmed
            .parse()
            .map_err(|_| "Max duration must be a valid number of seconds.".to_string())?;
        if !secs.is_finite() || secs <= 0.0 {
            return Err(
                "Max duration must be greater than 0 seconds (or leave blank for unlimited)."
                    .to_string(),
            );
        }
        Some(
            Duration::try_from_secs_f64(secs)
                .map_err(|_| "Max duration is too large.".to_string())?,
        )
    };

    Ok(ExecutionOptions {
        start_countdown,
        max_executions,
        max_duration,
        immediate_first,
        target_rule: None,
        foreground_provider: None,
        pixel_condition: None,
        color_provider: None,
    })
}

/// Validates a `TypeText` action from UI fields without ever echoing the entered text
/// in error messages.
pub fn parse_type_text_action_fields(
    text: &str,
    interval: Duration,
    trigger: ActionTrigger,
) -> Result<EditableAction, String> {
    if matches!(trigger, ActionTrigger::Interval) && interval.is_zero() {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    let char_count = text.chars().count();
    if char_count == 0 {
        return Err("Enter text to type.".to_string());
    }
    if char_count > MAX_TYPE_TEXT_CHARS {
        return Err(format!(
            "Text length ({char_count} chars) exceeds maximum of {MAX_TYPE_TEXT_CHARS} chars."
        ));
    }
    Ok(EditableAction::type_text(true, text, interval).with_trigger(trigger))
}

/// Parses a multi-click count (`1..=10`; empty = `1`).
pub fn parse_clicks_str(raw: &str) -> Result<u32, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(1);
    }
    let count: u32 = t
        .parse()
        .map_err(|_| format!("Clicks must be a whole number (1–{MAX_CLICKS})."))?;
    if !(1..=MAX_CLICKS).contains(&count) {
        return Err(format!("Clicks must be between 1 and {MAX_CLICKS}."));
    }
    Ok(count)
}

/// Parses and validates a mouse drag action from UI fields.
#[allow(clippy::too_many_arguments)]
pub fn parse_mouse_drag_action_fields(
    button_label: &str,
    start_x_str: &str,
    start_y_str: &str,
    end_x_str: &str,
    end_y_str: &str,
    duration_ms_str: &str,
    restore_cursor: bool,
    interval: Duration,
    trigger: ActionTrigger,
) -> Result<EditableAction, String> {
    if matches!(trigger, ActionTrigger::Interval) && interval.is_zero() {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    let button = MouseButton::parse_label(button_label.trim())
        .ok_or_else(|| format!("Unknown mouse button '{}'.", button_label.trim()))?;
    let sx: i32 = start_x_str
        .trim()
        .parse()
        .map_err(|_| "Drag start X must be a valid integer.".to_string())?;
    let sy: i32 = start_y_str
        .trim()
        .parse()
        .map_err(|_| "Drag start Y must be a valid integer.".to_string())?;
    let ex: i32 = end_x_str
        .trim()
        .parse()
        .map_err(|_| "Drag end X must be a valid integer.".to_string())?;
    let ey: i32 = end_y_str
        .trim()
        .parse()
        .map_err(|_| "Drag end Y must be a valid integer.".to_string())?;
    let dur_trimmed = duration_ms_str.trim();
    let duration_ms: u64 = if dur_trimmed.is_empty() {
        DEFAULT_DRAG_DURATION_MS
    } else {
        dur_trimmed
            .parse()
            .map_err(|_| format!("Drag duration must be 0-{MAX_DRAG_DURATION_MS} ms."))?
    };
    if duration_ms > MAX_DRAG_DURATION_MS {
        return Err(format!(
            "Drag duration must be between 0 and {MAX_DRAG_DURATION_MS} ms."
        ));
    }
    Ok(EditableAction::mouse_drag(
        true,
        button,
        MousePosition::Fixed { x: sx, y: sy },
        MousePosition::Fixed { x: ex, y: ey },
        duration_ms,
        DEFAULT_DRAG_STEPS,
        restore_cursor,
        interval,
    )
    .with_trigger(trigger))
}

/// Parses a scroll action from UI fields (`direction_idx`: `0`=Up, `1`=Down, `2`=Right,
/// `3`=Left; `amount_str`: positive integer `1..=12000`, `120` = 1 standard notch).
pub fn parse_scroll_action_fields(
    direction_idx: usize,
    amount_str: &str,
    interval: Duration,
    trigger: ActionTrigger,
) -> Result<EditableAction, String> {
    if matches!(trigger, ActionTrigger::Interval) && interval.is_zero() {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    let amount: i32 = amount_str
        .trim()
        .parse()
        .map_err(|_| "Scroll amount must be a whole number (1–12000).".to_string())?;
    if !(1..=12_000).contains(&amount) {
        return Err("Scroll amount must be between 1 and 12000 (120 = 1 notch).".to_string());
    }
    let (vertical, delta) = match direction_idx {
        0 => (true, amount),
        1 => (true, -amount),
        2 => (false, amount),
        3 => (false, -amount),
        _ => return Err("Invalid scroll direction.".to_string()),
    };
    Ok(EditableAction::scroll(true, vertical, delta, interval).with_trigger(trigger))
}

/// 3-way mouse position mode shown in the editor UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MousePosMode {
    Current,
    Fixed,
    Relative,
}

/// Label for the standalone-modifier entry at index 0 of the editor's Key dropdown.
pub const STANDALONE_MODIFIER_KEY_LABEL: &str = "(Modifier only)";

/// Parses and validates inline action-editor fields with explicit left/right modifiers
/// and optional standalone modifier selection (`"(Modifier only)"`).
pub fn parse_action_fields_with_modifiers(
    key_label: &str,
    modifiers: &[Modifier],
    interval: Duration,
    hold_secs: &str,
) -> Result<EditableAction, String> {
    if interval.is_zero() {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    let trimmed_key = key_label.trim();
    if trimmed_key.is_empty() {
        return Err("Select a key.".to_string());
    }

    let chord = if trimmed_key.eq_ignore_ascii_case(STANDALONE_MODIFIER_KEY_LABEL) {
        if modifiers.len() != 1 {
            return Err("Select exactly one modifier for a standalone modifier press.".to_string());
        }
        KeyChord::modifier(modifiers[0])
    } else {
        let key = Key::ALL
            .iter()
            .copied()
            .find(|k| k.label().eq_ignore_ascii_case(trimmed_key))
            .ok_or_else(|| format!("Unknown key '{trimmed_key}'."))?;
        KeyChord::new(modifiers, key).map_err(|e| e.to_string())?
    };

    let hold_f64: f64 = hold_secs
        .trim()
        .parse()
        .map_err(|_| "Hold time must be a valid number of seconds.".to_string())?;
    let kb = KeyboardAction::with_hold_secs_f64(chord, hold_f64).map_err(|e| e.to_string())?;

    Ok(EditableAction::keyboard(true, chord, interval, kb.hold()))
}

/// Parses and validates inline action-editor fields into a keyboard [`EditableAction`]
/// using a pre-validated [`Duration`] interval.
pub fn parse_action_fields_with_interval(
    key_label: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
    interval: Duration,
    hold_secs: &str,
) -> Result<EditableAction, String> {
    let mut mods = Vec::new();
    if ctrl {
        mods.push(Modifier::LeftCtrl);
    }
    if shift {
        mods.push(Modifier::LeftShift);
    }
    if alt {
        mods.push(Modifier::LeftAlt);
    }
    if win {
        mods.push(Modifier::LeftWin);
    }
    parse_action_fields_with_modifiers(key_label, &mods, interval, hold_secs)
}

/// Parses and validates inline action-editor fields into a keyboard [`EditableAction`].
pub fn parse_action_fields(
    key_label: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
    interval_secs: &str,
    hold_secs: &str,
) -> Result<EditableAction, String> {
    let interval = parse_interval_secs(interval_secs)?;
    parse_action_fields_with_interval(key_label, ctrl, shift, alt, win, interval, hold_secs)
}

/// Parses and validates inline mouse action-editor fields using a pre-validated [`Duration`]
/// interval and 3-way [`MousePosMode`].
#[allow(clippy::too_many_arguments)]
pub fn parse_mouse_action_fields_with_mode(
    button_label: &str,
    mode: MousePosMode,
    x_or_dx_str: &str,
    y_or_dy_str: &str,
    restore_cursor: bool,
    interval: Duration,
    hold_secs: &str,
) -> Result<EditableAction, String> {
    if interval.is_zero() {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    let trimmed_btn = button_label.trim();
    let button = MouseButton::parse_label(trimmed_btn)
        .ok_or_else(|| format!("Unknown mouse button '{trimmed_btn}'."))?;

    let position = match mode {
        MousePosMode::Current => MousePosition::Current,
        MousePosMode::Fixed => {
            let x: i32 = x_or_dx_str
                .trim()
                .parse()
                .map_err(|_| "Mouse X coordinate must be a valid integer.".to_string())?;
            let y: i32 = y_or_dy_str
                .trim()
                .parse()
                .map_err(|_| "Mouse Y coordinate must be a valid integer.".to_string())?;
            MousePosition::Fixed { x, y }
        }
        MousePosMode::Relative => {
            let dx: i32 = x_or_dx_str
                .trim()
                .parse()
                .map_err(|_| "Mouse dX offset must be a valid integer.".to_string())?;
            let dy: i32 = y_or_dy_str
                .trim()
                .parse()
                .map_err(|_| "Mouse dY offset must be a valid integer.".to_string())?;
            MousePosition::Relative { dx, dy }
        }
    };

    let restore = match mode {
        MousePosMode::Fixed => restore_cursor,
        MousePosMode::Current | MousePosMode::Relative => false,
    };

    let hold_f64: f64 = hold_secs
        .trim()
        .parse()
        .map_err(|_| "Hold time must be a valid number of seconds.".to_string())?;
    let mouse = MouseAction::with_hold_secs_f64(button, position, hold_f64, restore)
        .map_err(|e| e.to_string())?;

    Ok(EditableAction::mouse(
        true,
        button,
        position,
        restore,
        interval,
        mouse.hold(),
    ))
}

/// Parses and validates inline mouse action-editor fields into a mouse [`EditableAction`].
pub fn parse_mouse_action_fields(
    button_label: &str,
    fixed_pos: bool,
    x_str: &str,
    y_str: &str,
    restore_cursor: bool,
    interval_secs: &str,
    hold_secs: &str,
) -> Result<EditableAction, String> {
    let interval = parse_interval_secs(interval_secs)?;
    let mode = if fixed_pos {
        MousePosMode::Fixed
    } else {
        MousePosMode::Current
    };
    parse_mouse_action_fields_with_mode(
        button_label,
        mode,
        x_str,
        y_str,
        restore_cursor,
        interval,
        hold_secs,
    )
}

/// Parses non-negative integer `(hours, minutes, seconds, milliseconds)` into a strictly
/// positive [`Duration`]. Empty fields are treated as `0`.
pub fn parse_interval_hmsms(
    hours: &str,
    mins: &str,
    secs: &str,
    ms: &str,
) -> Result<Duration, String> {
    fn parse_part(raw: &str, label: &str) -> Result<u64, String> {
        let t = raw.trim();
        if t.is_empty() {
            return Ok(0);
        }
        t.parse::<u64>()
            .map_err(|_| format!("{label} must be a whole number (0 or greater)."))
    }

    let h = parse_part(hours, "Hours")?;
    let m = parse_part(mins, "Minutes")?;
    let s = parse_part(secs, "Seconds")?;
    let millis = parse_part(ms, "Milliseconds")?;

    let h_ms = h
        .checked_mul(3_600_000)
        .ok_or_else(|| "Interval is too large.".to_string())?;
    let m_ms = m
        .checked_mul(60_000)
        .ok_or_else(|| "Interval is too large.".to_string())?;
    let s_ms = s
        .checked_mul(1_000)
        .ok_or_else(|| "Interval is too large.".to_string())?;
    let total_ms = h_ms
        .checked_add(m_ms)
        .and_then(|v| v.checked_add(s_ms))
        .and_then(|v| v.checked_add(millis))
        .ok_or_else(|| "Interval is too large.".to_string())?;
    if total_ms == 0 {
        return Err("Interval must be greater than 0 ms.".to_string());
    }
    Ok(Duration::from_millis(total_ms))
}

/// Decomposes a [`Duration`] into `(hours, minutes, seconds, milliseconds)`.
pub fn duration_to_hmsms(d: Duration) -> (u64, u64, u64, u64) {
    let total_ms = d.as_millis() as u64;
    let h = total_ms / 3_600_000;
    let rem = total_ms % 3_600_000;
    let m = rem / 60_000;
    let rem = rem % 60_000;
    let s = rem / 1_000;
    let ms = rem % 1_000;
    (h, m, s, ms)
}

fn parse_interval_secs(interval_secs: &str) -> Result<Duration, String> {
    let interval_f64: f64 = interval_secs
        .trim()
        .parse()
        .map_err(|_| "Interval must be a valid number of seconds.".to_string())?;
    if !interval_f64.is_finite() || interval_f64 <= 0.0 {
        return Err("Interval must be a finite number greater than 0 seconds.".to_string());
    }
    let interval = Duration::try_from_secs_f64(interval_f64)
        .map_err(|_| "Interval is too large to represent.".to_string())?;
    if interval.is_zero() {
        return Err("Interval must be greater than 0 seconds.".to_string());
    }
    Ok(interval)
}

/// Errors returned by [`AppController`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    HotkeyConflict(Vec<HotkeyConflict>),
    EmergencyStopUnavailable { detail: String },
    EditWhileRunning { phase: Phase },
    InvalidActionIndex { index: usize },
    NoEnabledActions,
    Validation(String),
    Storage(StorageError),
    Profile(ProfileError),
    Control(ControlError),
    NoActiveRun,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::HotkeyConflict(conflicts) => {
                write!(f, "{} hotkey conflict(s) detected.", conflicts.len())
            }
            AppError::EmergencyStopUnavailable { detail } => {
                write!(f, "Emergency Stop hotkey is unavailable: {detail}")
            }
            AppError::EditWhileRunning { phase } => {
                write!(
                    f,
                    "Cannot edit actions while engine is {phase:?}. Stop automation first."
                )
            }
            AppError::InvalidActionIndex { index } => {
                write!(f, "Action {} does not exist.", index + 1)
            }
            AppError::NoEnabledActions => {
                f.write_str("Enable at least one action before starting.")
            }
            AppError::Validation(msg) => f.write_str(msg),
            AppError::Storage(err) => err.fmt(f),
            AppError::Profile(err) => err.fmt(f),
            AppError::Control(err) => err.fmt(f),
            AppError::NoActiveRun => f.write_str("No automation run is currently active."),
        }
    }
}

impl std::error::Error for AppError {}

/// Plain-language status string including a text/symbol indicator so status never relies
/// on color alone.
pub fn format_status(phase: Phase) -> String {
    match phase {
        Phase::Idle => "Status: [IDLE] Ready".to_string(),
        Phase::Running => "Status: [RUNNING] Active".to_string(),
        Phase::Paused => "Status: [PAUSED] Waiting".to_string(),
        Phase::Stopping => "Status: [STOPPING] Releasing inputs...".to_string(),
        Phase::Faulted => "Status: [FAULT] Check log / recover".to_string(),
    }
}

/// Builds a safe, non-conflicting default action plan for initial display.
pub fn default_plan() -> IntervalPlan {
    let actions = vec![
        IntervalAction::keyboard(
            0,
            KeyboardAction::press(KeyChord::key(Key::Space)),
            Duration::from_secs(10),
        )
        .expect("default interval is strictly positive"),
        IntervalAction::keyboard(
            1,
            KeyboardAction::press(KeyChord::key(Key::Enter)),
            Duration::from_secs(30),
        )
        .expect("default interval is strictly positive"),
    ];
    IntervalPlan::new(actions).expect("default plan intervals are strictly positive")
}

/// Builds the default editable actions matching [`default_plan`].
pub fn default_actions() -> Vec<EditableAction> {
    let mut actions = vec![
        EditableAction::keyboard(
            true,
            KeyChord::key(Key::Space),
            Duration::from_secs(10),
            Duration::ZERO,
        ),
        EditableAction::keyboard(
            true,
            KeyChord::key(Key::Enter),
            Duration::from_secs(30),
            Duration::ZERO,
        ),
    ];
    ensure_unique_action_ids(&mut actions);
    actions
}

struct NoopMouseSink;

impl MouseSink for NoopMouseSink {
    fn dispatch(&mut self, _events: &[MouseEvent]) -> Result<(), DispatchError> {
        Ok(())
    }
}

struct NoopTextSink;

impl TextSink for NoopTextSink {
    fn type_text(&mut self, _text: &str) -> Result<(), DispatchError> {
        Ok(())
    }
}

/// Owns the engine handle, editable action list, profile store, optional disk storage,
/// hotkey bindings, and bounded activity log.
pub struct AppController {
    engine: Option<EngineHandle>,
    log: ActivityLog,
    actions: Vec<EditableAction>,
    edit_history: EditHistory<Vec<EditableAction>>,
    profiles: ProfileStore,
    storage: Option<StorageLocation>,
    persistence_read_only: bool,
    plan: IntervalPlan,
    mode: RunMode,
    sequence_repeat: SequenceRepeat,
    execution_options: ExecutionOptions,
    target_rule: Option<TargetWindowRule>,
    foreground_provider: Option<Arc<dyn ForegroundProvider>>,
    pixel_condition: Option<PixelCondition>,
    color_provider: Option<Arc<dyn ScreenColorProvider>>,
    schedule_plan: SchedulePlan,
    wall_clock: Arc<dyn WallClock>,
    hotkeys: Vec<HotkeyBinding>,
    active_run_gen: Option<u64>,
    stats: ExecutionStats,
    emergency_stop_available: bool,
    emergency_stop_reason: Option<String>,
}

impl AppController {
    /// Constructs an in-memory controller with any `InputSink` and `Clock` (safe for tests
    /// with `MockInput` + `FakeClock`/`MonotonicClock`; never touches disk or sends mouse input).
    pub fn new_with_sink(sink: Box<dyn InputSink + Send>, clock: Box<dyn Clock + Send>) -> Self {
        Self::new_with_sinks(sink, Box::new(NoopMouseSink), clock)
    }

    /// Constructs an in-memory controller with both keyboard and mouse sinks (and a no-op text sink).
    pub fn new_with_sinks(
        kb_sink: Box<dyn InputSink + Send>,
        mouse_sink: Box<dyn MouseSink + Send>,
        clock: Box<dyn Clock + Send>,
    ) -> Self {
        Self::new_with_all_sinks(kb_sink, mouse_sink, Box::new(NoopTextSink), clock)
    }

    /// Constructs a controller with keyboard, mouse, and Unicode text sinks.
    pub fn new_with_all_sinks(
        kb_sink: Box<dyn InputSink + Send>,
        mouse_sink: Box<dyn MouseSink + Send>,
        text_sink: Box<dyn TextSink + Send>,
        clock: Box<dyn Clock + Send>,
    ) -> Self {
        let mut log = ActivityLog::default();
        log.info("Otto initialized (idle).");
        Self {
            engine: Some(EngineHandle::spawn_with_sinks(
                kb_sink, mouse_sink, text_sink, clock,
            )),
            log,
            actions: default_actions(),
            edit_history: EditHistory::default_bounded(),
            profiles: ProfileStore::default_store(),
            storage: None,
            persistence_read_only: false,
            plan: default_plan(),
            mode: RunMode::Interval,
            sequence_repeat: SequenceRepeat::Once,
            execution_options: ExecutionOptions::default(),
            target_rule: None,
            foreground_provider: None,
            pixel_condition: None,
            color_provider: None,
            schedule_plan: default_schedule_plan(),
            wall_clock: Arc::new(FallbackWallClock),
            hotkeys: HotkeyBinding::default_bindings(),
            active_run_gen: None,
            stats: ExecutionStats::default(),
            emergency_stop_available: true,
            emergency_stop_reason: None,
        }
    }

    /// Attaches a resolved [`StorageLocation`] and loads existing configuration resiliently.
    /// Never overwrites newer unsupported schema versions.
    pub fn attach_storage(&mut self, location: StorageLocation) {
        let mode_label = location.mode.label();
        match load_store(&location) {
            LoadOutcome::Loaded { store } => {
                self.actions = store.active_profile().actions.clone();
                self.target_rule = store.active_profile().target_rule.clone();
                self.profiles = store;
                self.edit_history.clear();
                self.persistence_read_only = false;
                self.log.info(format!(
                    "Loaded configuration ({mode_label} mode) from '{}'.",
                    location.config_path.display()
                ));
            }
            LoadOutcome::DefaultLoaded { store, warning } => {
                self.actions = store.active_profile().actions.clone();
                self.target_rule = store.active_profile().target_rule.clone();
                self.profiles = store;
                self.edit_history.clear();
                self.persistence_read_only = false;
                if let Some(w) = warning {
                    self.log.warn(w);
                } else {
                    self.log.info(format!(
                        "No saved configuration found ({mode_label} mode); using defaults."
                    ));
                }
            }
            LoadOutcome::ReadOnlyUnsupportedVersion { warning, .. } => {
                self.edit_history.clear();
                self.persistence_read_only = true;
                self.log.error(warning);
            }
            LoadOutcome::RecoveredFromCorruption { store, warning, .. } => {
                self.actions = store.active_profile().actions.clone();
                self.target_rule = store.active_profile().target_rule.clone();
                self.profiles = store;
                self.edit_history.clear();
                self.persistence_read_only = false;
                self.log.warn(warning);
            }
        }
        self.storage = Some(location);
    }

    pub fn is_persistence_read_only(&self) -> bool {
        self.persistence_read_only
    }

    pub fn profiles(&self) -> &ProfileStore {
        &self.profiles
    }

    pub fn mode(&self) -> RunMode {
        self.mode
    }

    /// Switches execution mode (Idle-only).
    pub fn set_mode(&mut self, mode: RunMode) -> Result<(), AppError> {
        self.ensure_idle()?;
        self.mode = mode;
        let label = match mode {
            RunMode::Interval => "Interval",
            RunMode::Sequence => "Sequence",
            RunMode::Scheduled => "Scheduled (Daily 09:00:00 default)",
        };
        self.log.info(format!("Mode set to {label}."));
        Ok(())
    }

    pub fn execution_options(&self) -> &ExecutionOptions {
        &self.execution_options
    }

    /// Updates [`ExecutionOptions`] (Idle-only).
    pub fn set_execution_options(&mut self, options: ExecutionOptions) -> Result<(), AppError> {
        self.ensure_idle()?;
        self.execution_options = options;
        Ok(())
    }

    pub fn target_rule(&self) -> Option<&TargetWindowRule> {
        self.target_rule.as_ref()
    }

    /// Updates the optional target-window focus rule for the active profile (Idle-only)
    /// and persists immediately when storage is attached.
    pub fn set_target_rule(&mut self, rule: Option<TargetWindowRule>) -> Result<(), AppError> {
        self.ensure_idle()?;
        self.target_rule = rule.clone();
        self.profiles.active_profile_mut().target_rule = rule;
        self.persist_if_enabled();
        Ok(())
    }

    /// Pure hook-free lookup returning the index of the first profile whose
    /// `target_rule` is restricted and matches `win` (or `None`).
    pub fn find_matching_profile_for_window(
        &self,
        win: &crate::display::ForegroundWindowInfo,
    ) -> Option<usize> {
        self.profiles.profiles.iter().position(|p| {
            p.target_rule
                .as_ref()
                .is_some_and(|rule| !rule.is_unrestricted() && rule.matches(win))
        })
    }

    /// Installs the hook-free [`ForegroundProvider`] used when a target-window rule is active.
    pub fn set_foreground_provider(&mut self, provider: Arc<dyn ForegroundProvider>) {
        self.foreground_provider = Some(provider);
    }

    pub fn pixel_condition(&self) -> Option<&PixelCondition> {
        self.pixel_condition.as_ref()
    }

    /// Updates the optional screen-pixel color condition (Idle-only).
    pub fn set_pixel_condition(&mut self, cond: Option<PixelCondition>) -> Result<(), AppError> {
        self.ensure_idle()?;
        self.pixel_condition = cond;
        Ok(())
    }

    /// Installs the hook-free [`ScreenColorProvider`] used when a pixel condition is active.
    pub fn set_color_provider(&mut self, provider: Arc<dyn ScreenColorProvider>) {
        self.color_provider = Some(provider);
    }

    pub fn schedule_plan(&self) -> &SchedulePlan {
        &self.schedule_plan
    }

    /// Updates the [`SchedulePlan`] used in [`RunMode::Scheduled`] (Idle-only).
    pub fn set_schedule_plan(&mut self, plan: SchedulePlan) -> Result<(), AppError> {
        self.ensure_idle()?;
        self.schedule_plan = plan;
        Ok(())
    }

    /// Overrides the local wall-clock source (production wires Win32 `GetLocalTime`).
    pub fn set_wall_clock(&mut self, wall_clock: Arc<dyn WallClock>) {
        self.wall_clock = wall_clock;
    }

    pub fn sequence_repeat(&self) -> SequenceRepeat {
        self.sequence_repeat
    }

    /// Updates repeat count for [`RunMode::Sequence`] (Idle-only).
    pub fn set_sequence_repeat(&mut self, repeat: SequenceRepeat) -> Result<(), AppError> {
        self.ensure_idle()?;
        if matches!(repeat, SequenceRepeat::Count(0)) {
            return Err(AppError::Validation(
                "Repeat count must be at least 1.".to_string(),
            ));
        }
        self.sequence_repeat = repeat;
        Ok(())
    }

    /// Default directory used for one-click Export/Import when no file dialog is shown.
    pub fn default_export_path(&self) -> std::path::PathBuf {
        let base = self
            .storage
            .as_ref()
            .map(|s| s.dir.clone())
            .unwrap_or_else(std::env::temp_dir);
        let id = &self.profiles.active_profile().id.0;
        base.join(format!("exported-{id}.json"))
    }

    /// Default path used for full-configuration backup export/import.
    pub fn default_full_backup_path(&self) -> std::path::PathBuf {
        let base = self
            .storage
            .as_ref()
            .map(|s| s.dir.clone())
            .unwrap_or_else(std::env::temp_dir);
        base.join("otto-config-backup.json")
    }

    /// Exports the full configuration (all profiles, hotkeys, target rules, and settings)
    /// to `path` via temp-file + atomic rename without mutating the active store.
    pub fn export_full_config_to_path(&self, path: &std::path::Path) -> Result<(), AppError> {
        let mut store = self.profiles.clone();
        store.active_profile_mut().actions = self.actions.clone();
        let json = crate::profiles::export_full_config_json(&store);
        let parent = path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let tmp_path = parent.join("otto-config-backup.json.tmp");
        std::fs::write(&tmp_path, json.as_bytes()).map_err(|e| {
            AppError::Storage(StorageError::NotWritable {
                dir: parent.clone(),
                mode: crate::profiles::StorageMode::Portable,
                detail: e.to_string(),
            })
        })?;
        let _ = std::fs::remove_file(path);
        if let Err(e) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::Storage(StorageError::NotWritable {
                dir: parent,
                mode: crate::profiles::StorageMode::Portable,
                detail: e.to_string(),
            }));
        }
        Ok(())
    }

    /// Strictly imports a full configuration backup from `path` (Idle-only, never auto-starts).
    ///
    /// Leaves the active store completely untouched on malformed JSON or unsupported schema version.
    pub fn import_full_config_from_file(&mut self, path: &std::path::Path) -> Result<(), AppError> {
        self.ensure_idle()?;
        let content = std::fs::read_to_string(path).map_err(|e| {
            AppError::Storage(StorageError::Corrupt {
                detail: format!("could not read '{}': {e}", path.display()),
            })
        })?;
        let parsed =
            crate::profiles::import_full_config_json(&content).map_err(AppError::Storage)?;
        self.profiles = parsed;
        self.actions = self.profiles.active_profile().actions.clone();
        self.target_rule = self.profiles.active_profile().target_rule.clone();
        self.edit_history.clear();
        self.log.info(format!(
            "Imported full configuration ({} profile(s)) from '{}'.",
            self.profiles.profiles.len(),
            path.display()
        ));
        self.persist_if_enabled();
        Ok(())
    }

    /// Updates a profile's optional global switch hotkey after validating no collision with
    /// global control hotkeys or other profiles. Persists immediately when storage is attached.
    pub fn set_profile_hotkey(
        &mut self,
        id: &ProfileId,
        hotkey: Option<HotkeyBinding>,
    ) -> Result<(), AppError> {
        self.profiles
            .set_profile_hotkey(id, hotkey, &self.hotkeys)
            .map_err(AppError::Profile)?;
        let name = self
            .profiles
            .profiles
            .iter()
            .find(|p| &p.id == id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        match hotkey {
            Some(b) => self
                .log
                .info(format!("Set hotkey for profile '{name}' to {b}.")),
            None => self
                .log
                .info(format!("Cleared hotkey for profile '{name}'.")),
        }
        self.persist_if_enabled();
        Ok(())
    }

    /// Returns `(profile_index, binding)` pairs for all profiles with a switch hotkey assigned.
    pub fn profile_hotkey_bindings(&self) -> Vec<(usize, HotkeyBinding)> {
        self.profiles
            .profiles
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.hotkey.map(|b| (i, b)))
            .collect()
    }

    /// Handles a profile-specific global hotkey press.
    ///
    /// Switches immediately when `Idle`. Refuses cleanly without interrupting an active run.
    pub fn handle_profile_hotkey(&mut self, profile_index: usize) -> bool {
        let Some(profile) = self.profiles.profiles.get(profile_index) else {
            return false;
        };
        let target_id = profile.id.clone();
        let target_name = profile.name.clone();
        if self.snapshot().phase != Phase::Idle {
            self.log.warn(format!(
                "Cannot switch to profile '{target_name}' via hotkey while automation is active."
            ));
            return false;
        }
        if self.profiles.active_profile_id == target_id {
            return false;
        }
        if let Ok(switched) = self.profiles.select_profile(&target_id) {
            self.actions = switched.actions.clone();
            self.target_rule = switched.target_rule.clone();
            self.edit_history.clear();
            self.log
                .info(format!("Switched to profile '{target_name}' via hotkey."));
            self.persist_if_enabled();
            true
        } else {
            false
        }
    }

    /// Switches the active profile (Idle-only), syncs editable actions, and persists.
    pub fn select_profile(&mut self, id: &ProfileId) -> Result<(), AppError> {
        self.ensure_idle()?;
        let (actions, target_rule) = {
            let p = self
                .profiles
                .select_profile(id)
                .map_err(AppError::Profile)?;
            (p.actions.clone(), p.target_rule.clone())
        };
        self.actions = actions;
        self.target_rule = target_rule;
        self.edit_history.clear();
        let name = self.profiles.active_profile().name.clone();
        self.log.info(format!("Switched to profile '{name}'."));
        self.persist_if_enabled();
        Ok(())
    }

    /// Creates and selects a new profile initialized with default actions (Idle-only).
    pub fn create_profile(&mut self, name: &str) -> Result<ProfileId, AppError> {
        self.ensure_idle()?;
        let id = self
            .profiles
            .create_profile(name, default_actions())
            .map_err(AppError::Profile)?;
        let (actions, target_rule) = {
            let p = self
                .profiles
                .select_profile(&id)
                .map_err(AppError::Profile)?;
            (p.actions.clone(), p.target_rule.clone())
        };
        self.actions = actions;
        self.target_rule = target_rule;
        self.edit_history.clear();
        self.log.info(format!("Created profile '{name}'."));
        self.persist_if_enabled();
        Ok(id)
    }

    /// Returns the lowest unused `"Profile N"` name (`N >= 1`, case-insensitive).
    pub fn next_unused_profile_name(&self) -> String {
        let mut n = 1usize;
        loop {
            let candidate = format!("Profile {n}");
            let exists = self
                .profiles
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&candidate));
            if !exists {
                return candidate;
            }
            n = n.saturating_add(1);
        }
    }

    /// Renames the active profile (Idle-only), persists if enabled, and logs the result.
    pub fn rename_active_profile(&mut self, new_name: &str) -> Result<(), AppError> {
        self.ensure_idle()?;
        let active_id = self.profiles.active_profile_id.clone();
        let old_name = self.profiles.active_profile().name.clone();
        let trimmed = new_name.trim();
        self.profiles
            .rename_profile(&active_id, trimmed)
            .map_err(AppError::Profile)?;
        self.log
            .info(format!("Renamed profile '{old_name}' to '{trimmed}'."));
        self.persist_if_enabled();
        Ok(())
    }

    /// Deletes the active profile (Idle-only, respects last-profile guard).
    pub fn delete_active_profile(&mut self) -> Result<(), AppError> {
        self.ensure_idle()?;
        let active_id = self.profiles.active_profile_id.clone();
        let active_name = self.profiles.active_profile().name.clone();
        self.profiles
            .delete_profile(&active_id)
            .map_err(AppError::Profile)?;
        self.actions = self.profiles.active_profile().actions.clone();
        self.target_rule = self.profiles.active_profile().target_rule.clone();
        self.edit_history.clear();
        self.log.info(format!("Deleted profile '{active_name}'."));
        self.persist_if_enabled();
        Ok(())
    }

    /// Reorders a profile in the sidebar list without changing the active profile or run state.
    pub fn reorder_profile(&mut self, from: usize, to: usize) -> Result<(), AppError> {
        self.profiles
            .reorder_profile(from, to)
            .map_err(AppError::Profile)?;
        self.persist_if_enabled();
        Ok(())
    }

    /// Exports the active profile to `path`.
    pub fn export_active_profile_to_path(
        &mut self,
        path: &std::path::Path,
    ) -> Result<(), AppError> {
        let mut active = self.profiles.active_profile().clone();
        active.actions = self.actions.clone();
        export_profile_to_path(path, &active).map_err(AppError::Storage)?;
        self.log
            .info(format!("Exported profile to '{}'.", path.display()));
        Ok(())
    }

    /// Strictly imports a profile JSON file from `path` (Idle-only, never auto-starts).
    pub fn import_profile_from_file(
        &mut self,
        path: &std::path::Path,
    ) -> Result<ProfileId, AppError> {
        self.ensure_idle()?;
        let profile = import_profile_from_path(path).map_err(AppError::Storage)?;
        let json = export_profile_json(&profile);
        let id = self.import_profile_from_json(&json)?;
        self.log
            .info(format!("Imported profile from '{}'.", path.display()));
        Ok(id)
    }

    fn persist_if_enabled(&mut self) {
        self.profiles.active_profile_mut().actions = self.actions.clone();
        if self.persistence_read_only {
            return;
        }
        let Some(location) = self.storage.as_ref() else {
            return;
        };
        if let Err(err) = save_atomic(location, &self.profiles) {
            self.persistence_read_only = true;
            self.log
                .error(format!("Autosave disabled (read-only): {err}"));
        }
    }

    /// Exports the active profile (including current in-memory actions) as JSON.
    pub fn export_active_profile_json(&self) -> String {
        let mut active = self.profiles.active_profile().clone();
        active.actions = self.actions.clone();
        export_profile_json(&active)
    }

    /// Strictly imports a profile JSON string while `Idle`. Never auto-starts automation.
    pub fn import_profile_from_json(&mut self, json: &str) -> Result<ProfileId, AppError> {
        self.ensure_idle()?;
        let profile = import_profile_json(json).map_err(AppError::Storage)?;
        let base_name = profile.name.trim();
        let mut candidate = base_name.to_string();
        let mut n = 2u32;
        while self
            .profiles
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&candidate))
        {
            if n == 2 {
                candidate = format!("{base_name} (imported)");
            } else {
                candidate = format!("{base_name} (imported {n})");
            }
            n = n.saturating_add(1);
        }
        let id = self
            .profiles
            .create_profile(candidate.clone(), profile.actions)
            .map_err(AppError::Profile)?;
        self.log.info(format!("Imported profile '{candidate}'."));
        self.persist_if_enabled();
        Ok(id)
    }

    /// Duplicates the active profile while `Idle`, selects the new copy, and persists.
    pub fn duplicate_active_profile(&mut self) -> Result<ProfileId, AppError> {
        self.ensure_idle()?;
        // Ensure latest in-memory edits are included before cloning.
        self.profiles.active_profile_mut().actions = self.actions.clone();
        let active_id = self.profiles.active_profile_id.clone();
        let new_id = self
            .profiles
            .duplicate_profile(&active_id)
            .map_err(AppError::Profile)?;
        self.profiles
            .select_profile(&new_id)
            .map_err(AppError::Profile)?;
        self.actions = self.profiles.active_profile().actions.clone();
        self.target_rule = self.profiles.active_profile().target_rule.clone();
        self.edit_history.clear();
        let new_name = self.profiles.active_profile().name.clone();
        self.log
            .info(format!("Duplicated profile as '{new_name}'."));
        self.persist_if_enabled();
        Ok(new_id)
    }

    /// Creates and selects a new profile from a built-in [`crate::profiles::ProfileTemplate`]
    /// while `Idle`. Never auto-starts automation.
    pub fn create_profile_from_template(
        &mut self,
        template: crate::profiles::ProfileTemplate,
    ) -> Result<ProfileId, AppError> {
        self.ensure_idle()?;
        self.profiles.active_profile_mut().actions = self.actions.clone();
        let name = self.profiles.unique_name(template.label());
        let id = self
            .profiles
            .create_profile(name.clone(), template.actions())
            .map_err(AppError::Profile)?;
        self.profiles
            .select_profile(&id)
            .map_err(AppError::Profile)?;
        self.actions = self.profiles.active_profile().actions.clone();
        self.target_rule = self.profiles.active_profile().target_rule.clone();
        self.edit_history.clear();
        self.log
            .info(format!("Created profile '{name}' from template."));
        self.persist_if_enabled();
        Ok(id)
    }

    pub fn set_plan(&mut self, plan: IntervalPlan) {
        self.actions = plan
            .actions
            .iter()
            .map(|item| match &item.target {
                ActionTarget::Keyboard(kb) => {
                    EditableAction::keyboard(true, kb.chord(), item.interval, kb.hold())
                        .with_trigger(item.trigger)
                }
                ActionTarget::KeyDown(chord) => {
                    EditableAction::key_down(true, *chord, item.interval).with_trigger(item.trigger)
                }
                ActionTarget::KeyUp(chord) => {
                    EditableAction::key_up(true, *chord, item.interval).with_trigger(item.trigger)
                }
                ActionTarget::Mouse(m) => EditableAction::mouse(
                    true,
                    m.button(),
                    m.position(),
                    m.restore_cursor(),
                    item.interval,
                    m.hold(),
                )
                .with_trigger(item.trigger),
                ActionTarget::MouseMulti {
                    action: m,
                    clicks,
                    click_spacing,
                } => EditableAction::mouse_multi(
                    true,
                    m.button(),
                    m.position(),
                    m.restore_cursor(),
                    *clicks,
                    *click_spacing,
                    item.interval,
                    m.hold(),
                )
                .with_trigger(item.trigger),
                ActionTarget::MouseMove { position } => {
                    EditableAction::mouse_move(true, *position, item.interval)
                        .with_trigger(item.trigger)
                }
                ActionTarget::MouseDrag {
                    button,
                    start,
                    end,
                    duration_ms,
                    steps,
                    restore_cursor,
                } => EditableAction::mouse_drag(
                    true,
                    *button,
                    *start,
                    *end,
                    *duration_ms,
                    *steps,
                    *restore_cursor,
                    item.interval,
                )
                .with_trigger(item.trigger),
                ActionTarget::MouseScroll { vertical, delta } => {
                    EditableAction::scroll(true, *vertical, *delta, item.interval)
                        .with_trigger(item.trigger)
                }
                ActionTarget::TypeText { text } => {
                    EditableAction::type_text(true, text.clone(), item.interval)
                        .with_trigger(item.trigger)
                }
            })
            .collect();
        self.plan = plan;
    }

    pub fn settings(&self) -> &AppSettings {
        &self.profiles.settings
    }

    /// Updates persisted [`AppSettings`] and writes `config.json` when storage is enabled.
    pub fn update_settings(&mut self, settings: AppSettings) {
        self.profiles.settings = settings;
        self.persist_if_enabled();
    }

    pub fn storage_location(&self) -> Option<&StorageLocation> {
        self.storage.as_ref()
    }

    pub fn actions(&self) -> &[EditableAction] {
        &self.actions
    }

    fn ensure_idle(&self) -> Result<(), AppError> {
        let phase = self
            .engine
            .as_ref()
            .map_or(Phase::Idle, |e| e.state().phase);
        if phase != Phase::Idle {
            return Err(AppError::EditWhileRunning { phase });
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        self.edit_history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.edit_history.can_redo()
    }

    /// Restores the previous action-list snapshot while `Idle`.
    pub fn undo(&mut self) -> Result<bool, AppError> {
        self.ensure_idle()?;
        let current = self.actions.clone();
        let Some(prev) = self.edit_history.undo(current) else {
            return Ok(false);
        };
        self.actions = prev;
        self.log.info("Undid last action edit.");
        self.persist_if_enabled();
        Ok(true)
    }

    /// Re-applies a previously undone action-list snapshot while `Idle`.
    pub fn redo(&mut self) -> Result<bool, AppError> {
        self.ensure_idle()?;
        let current = self.actions.clone();
        let Some(next) = self.edit_history.redo(current) else {
            return Ok(false);
        };
        self.actions = next;
        self.log.info("Redid action edit.");
        self.persist_if_enabled();
        Ok(true)
    }

    pub fn add_action(&mut self, mut action: EditableAction) -> Result<usize, AppError> {
        self.ensure_idle()?;
        let _ = action.to_interval_action().map_err(AppError::Validation)?;
        if action.id.is_empty() || self.actions.iter().any(|a| a.id == action.id) {
            action.id = next_unused_action_id(&self.actions);
        }
        self.edit_history.push_undo(self.actions.clone());
        self.actions.push(action);
        let idx = self.actions.len() - 1;
        let summary = self.actions[idx].summary();
        self.log.info(format!("Added action {summary}."));
        self.persist_if_enabled();
        Ok(idx)
    }

    pub fn remove_action(&mut self, index: usize) -> Result<(), AppError> {
        self.ensure_idle()?;
        if index >= self.actions.len() {
            return Err(AppError::InvalidActionIndex { index });
        }
        self.edit_history.push_undo(self.actions.clone());
        let removed = self.actions.remove(index);
        self.log.info(format!(
            "Removed action {} ({}).",
            index + 1,
            removed.summary()
        ));

        // Adjust triggers referencing actions after `index`, and mark any trigger that
        // pointed directly at the deleted action as `Broken` so Otto never silently
        // converts it into an unintended repeating `Interval` action.
        for (i, item) in self.actions.iter_mut().enumerate() {
            match item.trigger {
                ActionTrigger::Interval
                | ActionTrigger::OnStart
                | ActionTrigger::OnCompletion
                | ActionTrigger::AfterElapsed { .. }
                | ActionTrigger::Broken { .. } => {}
                ActionTrigger::Before {
                    target_index,
                    delay,
                } => {
                    if target_index == index {
                        item.trigger = ActionTrigger::Broken {
                            deleted_target_1based: index + 1,
                        };
                        self.log.warn(format!(
                            "Action {} targeted removed action {}; marked Broken link (fix or delete before starting).",
                            i + 1,
                            index + 1
                        ));
                    } else if target_index > index {
                        item.trigger = ActionTrigger::Before {
                            target_index: target_index - 1,
                            delay,
                        };
                    }
                }
                ActionTrigger::After {
                    target_index,
                    delay,
                } => {
                    if target_index == index {
                        item.trigger = ActionTrigger::Broken {
                            deleted_target_1based: index + 1,
                        };
                        self.log.warn(format!(
                            "Action {} targeted removed action {}; marked Broken link (fix or delete before starting).",
                            i + 1,
                            index + 1
                        ));
                    } else if target_index > index {
                        item.trigger = ActionTrigger::After {
                            target_index: target_index - 1,
                            delay,
                        };
                    }
                }
            }
        }
        self.persist_if_enabled();
        Ok(())
    }

    pub fn toggle_action_enabled(&mut self, index: usize) -> Result<bool, AppError> {
        self.ensure_idle()?;
        if index >= self.actions.len() {
            return Err(AppError::InvalidActionIndex { index });
        }
        self.edit_history.push_undo(self.actions.clone());
        let item = &mut self.actions[index];
        item.enabled = !item.enabled;
        let now_enabled = item.enabled;
        let label = if now_enabled { "enabled" } else { "disabled" };
        self.log.info(format!("Action {} {label}.", index + 1));
        self.persist_if_enabled();
        Ok(now_enabled)
    }

    pub fn update_action(&mut self, index: usize, action: EditableAction) -> Result<(), AppError> {
        self.ensure_idle()?;
        if index >= self.actions.len() {
            return Err(AppError::InvalidActionIndex { index });
        }
        let _ = action.to_interval_action().map_err(AppError::Validation)?;
        self.edit_history.push_undo(self.actions.clone());
        let summary = action.summary();
        let prev_enabled = self.actions[index].enabled;
        let prev_id = self.actions[index].id.clone();
        self.actions[index] = EditableAction {
            id: prev_id,
            enabled: prev_enabled,
            ..action
        };
        self.log
            .info(format!("Updated action {} ({summary}).", index + 1));
        self.persist_if_enabled();
        Ok(())
    }

    /// Duplicates the action at `index`, inserting the clone at `index + 1` and shifting
    /// downstream `Before`/`After` trigger target indices so existing chains stay intact.
    pub fn duplicate_action(&mut self, index: usize) -> Result<usize, AppError> {
        self.ensure_idle()?;
        let Some(original) = self.actions.get(index) else {
            return Err(AppError::InvalidActionIndex { index });
        };
        let mut cloned = original.clone();
        self.edit_history.push_undo(self.actions.clone());
        cloned.id = next_unused_action_id(&self.actions);
        cloned.name = cloned
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|n| format!("{n} (copy)"));
        let insert_at = index + 1;
        self.actions.insert(insert_at, cloned);

        // Shift any Before/After reference pointing after `index` down by 1.
        for item in &mut self.actions {
            match item.trigger {
                ActionTrigger::Before {
                    target_index,
                    delay,
                } if target_index > index => {
                    item.trigger = ActionTrigger::Before {
                        target_index: target_index + 1,
                        delay,
                    };
                }
                ActionTrigger::After {
                    target_index,
                    delay,
                } if target_index > index => {
                    item.trigger = ActionTrigger::After {
                        target_index: target_index + 1,
                        delay,
                    };
                }
                _ => {}
            }
        }
        self.log.info(format!(
            "Duplicated action {} -> {}.",
            index + 1,
            insert_at + 1
        ));
        self.persist_if_enabled();
        Ok(insert_at)
    }

    fn swap_actions_and_remap(&mut self, a: usize, b: usize) {
        self.actions.swap(a, b);
        for item in &mut self.actions {
            match item.trigger {
                ActionTrigger::Before {
                    target_index,
                    delay,
                } => {
                    let remapped = if target_index == a {
                        b
                    } else if target_index == b {
                        a
                    } else {
                        target_index
                    };
                    item.trigger = ActionTrigger::Before {
                        target_index: remapped,
                        delay,
                    };
                }
                ActionTrigger::After {
                    target_index,
                    delay,
                } => {
                    let remapped = if target_index == a {
                        b
                    } else if target_index == b {
                        a
                    } else {
                        target_index
                    };
                    item.trigger = ActionTrigger::After {
                        target_index: remapped,
                        delay,
                    };
                }
                _ => {}
            }
        }
    }

    /// Moves the action at `index` one slot up (no-op at `0`), remapping `Before`/`After`
    /// chain target indices so reordering never breaks chains.
    pub fn move_action_up(&mut self, index: usize) -> Result<usize, AppError> {
        self.ensure_idle()?;
        if index >= self.actions.len() {
            return Err(AppError::InvalidActionIndex { index });
        }
        if index == 0 {
            return Ok(0);
        }
        let target = index - 1;
        self.edit_history.push_undo(self.actions.clone());
        self.swap_actions_and_remap(index, target);
        self.log
            .info(format!("Moved action {} up to {}.", index + 1, target + 1));
        self.persist_if_enabled();
        Ok(target)
    }

    /// Moves the action at `index` one slot down (no-op at last row), remapping
    /// `Before`/`After` chain target indices so reordering never breaks chains.
    pub fn move_action_down(&mut self, index: usize) -> Result<usize, AppError> {
        self.ensure_idle()?;
        if index >= self.actions.len() {
            return Err(AppError::InvalidActionIndex { index });
        }
        if index + 1 >= self.actions.len() {
            return Ok(index);
        }
        let target = index + 1;
        self.edit_history.push_undo(self.actions.clone());
        self.swap_actions_and_remap(index, target);
        self.log.info(format!(
            "Moved action {} down to {}.",
            index + 1,
            target + 1
        ));
        self.persist_if_enabled();
        Ok(target)
    }

    fn rebuild_plan(&mut self) -> Result<IntervalPlan, AppError> {
        // Reject any enabled broken link clearly before running full trigger validation.
        for (orig_idx, item) in self.actions.iter().enumerate() {
            if item.enabled
                && let ActionTrigger::Broken {
                    deleted_target_1based,
                } = item.trigger
            {
                return Err(AppError::Validation(format!(
                    "Action {} has a broken link (target #{deleted_target_1based} was deleted). Fix or disable it before starting.",
                    orig_idx + 1
                )));
            }
        }

        let enabled_triggers: Vec<ActionTrigger> = self
            .actions
            .iter()
            .map(|a| {
                if a.enabled {
                    a.trigger
                } else {
                    ActionTrigger::Interval
                }
            })
            .collect();
        validate_triggers(&enabled_triggers).map_err(AppError::Validation)?;

        // Map original action indices -> compact indices inside `enabled_items`.
        let mut index_map: Vec<Option<usize>> = Vec::with_capacity(self.actions.len());
        let mut next_idx = 0usize;
        for item in &self.actions {
            if item.enabled {
                index_map.push(Some(next_idx));
                next_idx += 1;
            } else {
                index_map.push(None);
            }
        }

        let mut enabled_items = Vec::with_capacity(next_idx);
        let mut has_enabled_root = false;
        for (orig_idx, item) in self.actions.iter().enumerate() {
            if !item.enabled {
                continue;
            }
            let mut action = item.to_interval_action().map_err(AppError::Validation)?;
            action.trigger = match item.trigger {
                ActionTrigger::Interval => {
                    has_enabled_root = true;
                    ActionTrigger::Interval
                }
                ActionTrigger::OnStart => {
                    has_enabled_root = true;
                    ActionTrigger::OnStart
                }
                ActionTrigger::OnCompletion => {
                    has_enabled_root = true;
                    ActionTrigger::OnCompletion
                }
                ActionTrigger::AfterElapsed { elapsed_ms } => {
                    has_enabled_root = true;
                    ActionTrigger::AfterElapsed { elapsed_ms }
                }
                ActionTrigger::Broken {
                    deleted_target_1based,
                } => {
                    return Err(AppError::Validation(format!(
                        "Action {} has a broken link (target #{deleted_target_1based} was deleted). Fix or disable it before starting.",
                        orig_idx + 1
                    )));
                }
                ActionTrigger::Before {
                    target_index,
                    delay,
                } => {
                    let Some(remapped) = index_map.get(target_index).copied().flatten() else {
                        return Err(AppError::Validation(format!(
                            "Action {} runs before disabled Action {}. Enable Action {} or change Action {}'s trigger.",
                            orig_idx + 1,
                            target_index + 1,
                            target_index + 1,
                            orig_idx + 1
                        )));
                    };
                    ActionTrigger::Before {
                        target_index: remapped,
                        delay,
                    }
                }
                ActionTrigger::After {
                    target_index,
                    delay,
                } => {
                    let Some(remapped) = index_map.get(target_index).copied().flatten() else {
                        return Err(AppError::Validation(format!(
                            "Action {} runs after disabled Action {}. Enable Action {} or change Action {}'s trigger.",
                            orig_idx + 1,
                            target_index + 1,
                            target_index + 1,
                            orig_idx + 1
                        )));
                    };
                    ActionTrigger::After {
                        target_index: remapped,
                        delay,
                    }
                }
            };
            enabled_items.push(action);
        }

        if enabled_items.is_empty() {
            return Err(AppError::NoEnabledActions);
        }
        if !has_enabled_root {
            return Err(AppError::Validation(
                "Enable at least one 'On interval' action to drive chained actions.".to_string(),
            ));
        }

        let plan =
            IntervalPlan::new(enabled_items).map_err(|e| AppError::Validation(e.to_string()))?;
        self.plan = plan.clone();
        Ok(plan)
    }

    pub fn log_error(&mut self, message: impl Into<String>) {
        self.log.error(message);
    }

    pub fn hotkeys(&self) -> &[HotkeyBinding] {
        &self.hotkeys
    }

    /// Formats the active binding for `role` (e.g. `"F8"` or `"Ctrl+F9"`).
    pub fn hotkey_label(&self, role: ControlHotkeyRole) -> String {
        let Some(binding) = self.hotkeys.iter().find(|b| b.role == role) else {
            return match role {
                ControlHotkeyRole::Toggle => "F8".to_string(),
                ControlHotkeyRole::EmergencyStop => "F9".to_string(),
            };
        };
        if binding.modifiers.is_empty() {
            binding.key.label().to_string()
        } else {
            format!("{}+{}", binding.modifiers, binding.key.label())
        }
    }

    /// Updates one global control hotkey binding while `Idle`.
    ///
    /// Rejects duplicate bindings (`Toggle == EmergencyStop`) and any conflict with
    /// enabled keyboard actions. Returns the updated binding list so the UI thread
    /// can re-register OS hotkeys.
    pub fn update_hotkey_binding(
        &mut self,
        role: ControlHotkeyRole,
        new_key: Key,
        new_mods: crate::hotkeys::conflict::HotkeyModifiers,
    ) -> Result<Vec<HotkeyBinding>, AppError> {
        self.ensure_idle()?;
        let mut candidate = self.hotkeys.clone();
        if let Some(existing) = candidate.iter_mut().find(|b| b.role == role) {
            existing.key = new_key;
            existing.modifiers = new_mods;
        } else {
            candidate.push(HotkeyBinding {
                role,
                key: new_key,
                modifiers: new_mods,
            });
        }

        let mut conflicts = validate_hotkey_bindings(&candidate);
        let kb_actions: Vec<KeyboardAction> = self
            .actions
            .iter()
            .filter(|a| a.enabled)
            .filter_map(|a| {
                let ia = a.to_interval_action().ok()?;
                match ia.target {
                    ActionTarget::Keyboard(kb) => Some(kb),
                    _ => None,
                }
            })
            .collect();
        conflicts.extend(validate_actions_against_hotkeys(&kb_actions, &candidate));
        if !conflicts.is_empty() {
            for c in &conflicts {
                self.log.error(c.to_string());
            }
            return Err(AppError::HotkeyConflict(conflicts));
        }
        // Reject colliding with any existing profile-specific switch hotkey.
        if let Some(p) = self.profiles.profiles.iter().find(|p| {
            p.hotkey
                .is_some_and(|h| h.key == new_key && h.modifiers == new_mods)
        }) {
            let msg = format!(
                "Hotkey '{new_mods}{}' is already assigned to profile '{}'.",
                new_key.label(),
                p.name
            );
            self.log.error(msg.clone());
            return Err(AppError::Profile(
                crate::profiles::ProfileError::HotkeyConflict { detail: msg },
            ));
        }

        self.hotkeys = candidate.clone();
        let label = self.hotkey_label(role);
        self.log
            .info(format!("Updated {} hotkey to {label}.", role.label()));
        Ok(candidate)
    }

    pub fn set_hotkeys(&mut self, hotkeys: Vec<HotkeyBinding>) {
        self.hotkeys = hotkeys;
    }

    /// Updates whether the global Emergency Stop hotkey is registered and usable.
    pub fn set_emergency_stop_available(&mut self, available: bool, reason: Option<String>) {
        self.emergency_stop_available = available;
        self.emergency_stop_reason = reason.clone();
        if available {
            self.log
                .info("Global hotkeys active (Start/Pause: F8, Emergency Stop: F9).");
        } else {
            let detail = reason.unwrap_or_else(|| "registration failed".to_string());
            self.log.error(format!(
                "Emergency Stop hotkey unavailable ({detail}); Start is blocked."
            ));
        }
    }

    pub fn log_info(&mut self, message: impl Into<String>) {
        self.log.info(message);
    }

    /// Clones the shared engine [`Control`] handle so the hotkey forwarder can call
    /// non-blocking `request_cancel` directly without waiting for the UI thread.
    pub fn control(&self) -> Option<Arc<Control>> {
        self.engine.as_ref().map(|e| Arc::clone(e.control()))
    }

    pub fn active_run_gen(&self) -> Option<u64> {
        self.active_run_gen
    }

    pub fn log_text(&self) -> String {
        self.log.format_lines()
    }

    /// Validates Emergency Stop availability, hotkey bindings, and cross-action conflicts
    /// before starting the engine.
    pub fn start(&mut self) -> Result<u64, AppError> {
        if !self.emergency_stop_available {
            let detail = self
                .emergency_stop_reason
                .clone()
                .unwrap_or_else(|| "Emergency Stop hotkey is not registered".to_string());
            self.log.error(format!(
                "Start blocked: Emergency Stop unavailable ({detail})."
            ));
            return Err(AppError::EmergencyStopUnavailable { detail });
        }

        let (run_plan, kb_actions): (RunPlan, Vec<KeyboardAction>) = match self.mode {
            RunMode::Interval => {
                let mut opts = self.execution_options.clone();
                opts.target_rule = self.target_rule.clone();
                opts.foreground_provider = self.foreground_provider.clone();
                opts.pixel_condition = self.pixel_condition;
                opts.color_provider = self.color_provider.clone();
                let plan = match self.rebuild_plan() {
                    Ok(p) => p.with_options(opts),
                    Err(err) => {
                        self.log.error(err.to_string());
                        return Err(err);
                    }
                };
                let kbs = plan
                    .actions
                    .iter()
                    .filter_map(|a| match a.target {
                        ActionTarget::Keyboard(kb) => Some(kb),
                        ActionTarget::KeyDown(chord) | ActionTarget::KeyUp(chord) => {
                            Some(KeyboardAction::press(chord))
                        }
                        ActionTarget::Mouse(_)
                        | ActionTarget::MouseMulti { .. }
                        | ActionTarget::MouseMove { .. }
                        | ActionTarget::MouseDrag { .. }
                        | ActionTarget::MouseScroll { .. }
                        | ActionTarget::TypeText { .. } => None,
                    })
                    .collect();
                (RunPlan::Interval(plan), kbs)
            }
            RunMode::Sequence => {
                let mut actions = Vec::new();
                let mut steps = Vec::new();
                let mut kbs = Vec::new();
                for item in &self.actions {
                    if !item.enabled {
                        continue;
                    }
                    let ia = match item.to_interval_action() {
                        Ok(a) => a,
                        Err(msg) => {
                            let err = AppError::Validation(msg);
                            self.log.error(err.to_string());
                            return Err(err);
                        }
                    };
                    if let ActionTarget::Keyboard(kb) = ia.target {
                        kbs.push(kb);
                    } else if let ActionTarget::KeyDown(chord) | ActionTarget::KeyUp(chord) =
                        ia.target
                    {
                        kbs.push(KeyboardAction::press(chord));
                    }
                    let delay_before = match item.trigger {
                        ActionTrigger::Interval => item.interval,
                        ActionTrigger::OnStart | ActionTrigger::OnCompletion => Duration::ZERO,
                        ActionTrigger::AfterElapsed { elapsed_ms } => {
                            Duration::from_millis(elapsed_ms)
                        }
                        ActionTrigger::Before { delay, .. }
                        | ActionTrigger::After { delay, .. } => delay,
                        ActionTrigger::Broken {
                            deleted_target_1based,
                        } => {
                            let err = AppError::Validation(format!(
                                "Action has a broken link (target #{deleted_target_1based} was deleted). Fix or disable it before starting."
                            ));
                            self.log.error(err.to_string());
                            return Err(err);
                        }
                    };
                    let idx = actions.len();
                    actions.push(ia.target);
                    steps.push(SequenceStep {
                        action_index: idx,
                        delay_before,
                        hold: item.hold,
                    });
                }
                if actions.is_empty() {
                    let err = AppError::NoEnabledActions;
                    self.log.error(err.to_string());
                    return Err(err);
                }
                let plan = match SequencePlan::new(steps, self.sequence_repeat) {
                    Ok(p) => p,
                    Err(e) => {
                        let err = AppError::Validation(e.to_string());
                        self.log.error(err.to_string());
                        return Err(err);
                    }
                };
                (RunPlan::Sequence { actions, plan }, kbs)
            }
            RunMode::Scheduled => {
                if !self.schedule_plan.enabled {
                    let err = AppError::Validation("Schedule is disabled.".to_string());
                    self.log.error(err.to_string());
                    return Err(err);
                }
                let mut actions = Vec::new();
                let mut kbs = Vec::new();
                for item in &self.actions {
                    if !item.enabled {
                        continue;
                    }
                    if let ActionTrigger::Broken {
                        deleted_target_1based,
                    } = item.trigger
                    {
                        let err = AppError::Validation(format!(
                            "Action has a broken link (target #{deleted_target_1based} was deleted). Fix or disable it before starting."
                        ));
                        self.log.error(err.to_string());
                        return Err(err);
                    }
                    let ia = match item.to_interval_action() {
                        Ok(a) => a,
                        Err(msg) => {
                            let err = AppError::Validation(msg);
                            self.log.error(err.to_string());
                            return Err(err);
                        }
                    };
                    if let ActionTarget::Keyboard(kb) = ia.target {
                        kbs.push(kb);
                    } else if let ActionTarget::KeyDown(chord) | ActionTarget::KeyUp(chord) =
                        ia.target
                    {
                        kbs.push(KeyboardAction::press(chord));
                    }
                    actions.push(ia.target);
                }
                if actions.is_empty() {
                    let err = AppError::NoEnabledActions;
                    self.log.error(err.to_string());
                    return Err(err);
                }
                (
                    RunPlan::Scheduled {
                        schedule: self.schedule_plan.clone(),
                        actions,
                        wall_clock: Arc::clone(&self.wall_clock),
                        grace_secs: 60,
                        poll_interval: Duration::from_millis(250),
                    },
                    kbs,
                )
            }
        };

        let mut conflicts = validate_hotkey_bindings(&self.hotkeys);
        conflicts.extend(validate_actions_against_hotkeys(&kb_actions, &self.hotkeys));
        if !conflicts.is_empty() {
            for c in &conflicts {
                self.log.error(c.to_string());
            }
            return Err(AppError::HotkeyConflict(conflicts));
        }

        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.start_run(run_plan) {
            Ok(run_gen) => {
                self.active_run_gen = Some(run_gen);
                self.log.info(format!("Start requested (run #{run_gen})."));
                Ok(run_gen)
            }
            Err(err) => {
                self.log.error(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    /// Executes a single selected action once exclusively on the engine thread.
    ///
    /// Works even when the action is disabled in the list, enforces `Phase::Idle`,
    /// checks Emergency Stop availability and keyboard hotkey conflicts, and never
    /// logs typed text.
    pub fn test_action(&mut self, index: usize) -> Result<u64, AppError> {
        self.ensure_idle()?;
        let Some(item) = self.actions.get(index) else {
            return Err(AppError::InvalidActionIndex { index });
        };
        if !self.emergency_stop_available {
            let detail = self
                .emergency_stop_reason
                .clone()
                .unwrap_or_else(|| "Emergency Stop hotkey is not registered".to_string());
            self.log.error(format!(
                "Test blocked: Emergency Stop unavailable ({detail})."
            ));
            return Err(AppError::EmergencyStopUnavailable { detail });
        }

        let ia = match item.to_interval_action() {
            Ok(a) => a,
            Err(msg) => {
                let err = AppError::Validation(msg);
                self.log.error(err.to_string());
                return Err(err);
            }
        };

        if let ActionTarget::Keyboard(kb) = ia.target {
            let mut conflicts = validate_hotkey_bindings(&self.hotkeys);
            conflicts.extend(validate_actions_against_hotkeys(&[kb], &self.hotkeys));
            if !conflicts.is_empty() {
                for c in &conflicts {
                    self.log.error(c.to_string());
                }
                return Err(AppError::HotkeyConflict(conflicts));
            }
        }

        let step = SequenceStep {
            action_index: 0,
            delay_before: Duration::ZERO,
            hold: item.hold,
        };
        let plan = SequencePlan::new(vec![step], SequenceRepeat::Once)
            .map_err(|e| AppError::Validation(e.to_string()))?;
        let run_plan = RunPlan::Sequence {
            actions: vec![ia.target],
            plan,
        };

        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.start_run(run_plan) {
            Ok(run_gen) => {
                self.active_run_gen = Some(run_gen);
                self.log
                    .info(format!("Testing action #{} once.", index + 1));
                Ok(run_gen)
            }
            Err(err) => {
                self.log.error(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn pause(&mut self) -> Result<(), AppError> {
        let Some(run_gen) = self.active_run_gen else {
            return Err(AppError::NoActiveRun);
        };
        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.pause(run_gen) {
            Ok(()) => {
                self.log.info(format!("Pause requested (run #{run_gen})."));
                Ok(())
            }
            Err(err) => {
                self.log.warn(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn resume(&mut self) -> Result<(), AppError> {
        let Some(run_gen) = self.active_run_gen else {
            return Err(AppError::NoActiveRun);
        };
        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.resume(run_gen) {
            Ok(()) => {
                self.log.info(format!("Resume requested (run #{run_gen})."));
                Ok(())
            }
            Err(err) => {
                self.log.warn(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn stop(&mut self) {
        if let (Some(run_gen), Some(engine)) = (self.active_run_gen, self.engine.as_ref()) {
            engine.stop(run_gen);
            self.log.info(format!("Stop requested (run #{run_gen})."));
        } else {
            self.log.info("Stop requested while idle.");
        }
    }

    pub fn recover(&mut self) {
        if let Some(engine) = self.engine.as_ref() {
            engine.recover();
            self.log.info("Recovery requested.");
        }
    }

    /// Revalidates `targets` when the display topology changes (`WM_DISPLAYCHANGE`).
    ///
    /// Stops active automation (`Running`/`Paused`) immediately if any target becomes
    /// invalid or if monitor enumeration fails. Never silently redirects targets.
    pub fn handle_display_change(
        &mut self,
        provider: &dyn DisplayProvider,
        targets: &[MonitorTarget],
    ) -> TopologyStatus {
        let status = TopologyGuard::validate_targets(provider, targets);
        if let Some(warning) = TopologyGuard::format_topology_warning(&status) {
            self.log.warn(warning);
            let phase = self.snapshot().phase;
            if phase == Phase::Running || phase == Phase::Paused {
                self.stop();
            }
        } else {
            self.log
                .info("Display topology changed; all targets remain valid.");
        }
        status
    }

    /// Handles system sleep/resume and session lock/unlock events safely.
    ///
    /// - `Suspend` / `SessionLock` stop any active automation (`Running`/`Paused`) so no
    ///   keys remain held across sleep or lock screens.
    /// - `Resume` / `SessionUnlock` never auto-restart automation or replay missed ticks.
    pub fn handle_system_event(&mut self, event: SystemPowerEvent) {
        let phase = self.snapshot().phase;
        match event {
            SystemPowerEvent::Suspend => {
                if phase == Phase::Running || phase == Phase::Paused {
                    self.log
                        .warn("System suspending; stopping automation safely.");
                    self.stop();
                } else {
                    self.log.info("System suspending (already idle).");
                }
            }
            SystemPowerEvent::SessionLock => {
                if phase == Phase::Running || phase == Phase::Paused {
                    self.log.warn("Session locked; stopping automation safely.");
                    self.stop();
                } else {
                    self.log.info("Session locked (already idle).");
                }
            }
            SystemPowerEvent::Resume => {
                self.log
                    .info("System resumed; automation remains stopped until started manually.");
            }
            SystemPowerEvent::SessionUnlock => {
                self.log
                    .info("Session unlocked; automation remains stopped until started manually.");
            }
        }
    }

    /// Handles a global control hotkey press.
    ///
    /// - `EmergencyStop` is **always** honored immediately and never suppressed.
    /// - `Toggle` transitions `Idle -> Running -> Paused -> Running` and is ignored during
    ///   `Stopping` or `Faulted`.
    pub fn handle_hotkey_event(&mut self, role: ControlHotkeyRole) {
        let binding_label = self
            .hotkeys
            .iter()
            .find(|b| b.role == role)
            .map(|b| b.to_string())
            .unwrap_or_else(|| role.label().to_string());

        match role {
            ControlHotkeyRole::EmergencyStop => {
                self.log
                    .warn(format!("Emergency Stop hotkey ({binding_label}) pressed."));
                self.stop();
            }
            ControlHotkeyRole::Toggle => {
                let phase = self.snapshot().phase;
                match phase {
                    Phase::Idle => {
                        self.log.info(format!(
                            "Toggle hotkey ({binding_label}) pressed: starting."
                        ));
                        let _ = self.start();
                    }
                    Phase::Running => {
                        self.log
                            .info(format!("Toggle hotkey ({binding_label}) pressed: pausing."));
                        let _ = self.pause();
                    }
                    Phase::Paused => {
                        self.log.info(format!(
                            "Toggle hotkey ({binding_label}) pressed: resuming."
                        ));
                        let _ = self.resume();
                    }
                    Phase::Stopping | Phase::Faulted => {
                        self.log.warn(format!(
                            "Toggle hotkey ({binding_label}) ignored while {phase:?}."
                        ));
                    }
                }
            }
        }
    }

    /// Non-blocking drain of pending [`EngineEvent`]s into the activity log.
    pub fn drain_events(&mut self) -> usize {
        let Some(engine) = self.engine.as_ref() else {
            return 0;
        };
        let mut count = 0;
        while let Some(event) = engine.try_recv_event() {
            count += 1;
            match event {
                EngineEvent::Started { run_gen } => {
                    self.active_run_gen = Some(run_gen);
                    self.stats.dispatched_count = 0;
                    self.stats.error_count = 0;
                    self.stats.last_elapsed = Duration::ZERO;
                    self.stats.run_started_at = Some(Instant::now());
                    self.stats.last_stop_reason = None;
                    self.log.info(format!("Run #{run_gen} started."));
                }
                EngineEvent::Paused { run_gen } => {
                    self.log
                        .info(format!("Run #{run_gen} paused (held inputs released)."));
                }
                EngineEvent::Resumed { run_gen } => {
                    self.log.info(format!("Run #{run_gen} resumed."));
                }
                EngineEvent::Acknowledged { run_gen } => {
                    self.log
                        .info(format!("Stop acknowledged for run #{run_gen}."));
                }
                EngineEvent::Stopped { run_gen } => {
                    if self.active_run_gen == Some(run_gen) {
                        self.active_run_gen = None;
                    }
                    if let Some(started) = self.stats.run_started_at.take() {
                        self.stats.last_elapsed = started.elapsed();
                    }
                    self.stats.last_stop_reason = Some("Stopped cleanly".to_string());
                    self.log.info(format!("Run #{run_gen} stopped cleanly."));
                }
                EngineEvent::StoppedWithReason { run_gen, reason } => {
                    if self.active_run_gen == Some(run_gen) {
                        self.active_run_gen = None;
                    }
                    if let Some(started) = self.stats.run_started_at.take() {
                        self.stats.last_elapsed = started.elapsed();
                    }
                    self.stats.last_stop_reason = Some(reason.clone());
                    self.log.warn(format!("Run #{run_gen}: {reason}"));
                }
                EngineEvent::Faulted { detail } => {
                    if let Some(started) = self.stats.run_started_at.take() {
                        self.stats.last_elapsed = started.elapsed();
                    }
                    self.stats.last_stop_reason = Some("Faulted".to_string());
                    self.log.error(format!("Engine fault: {detail}"));
                }
                EngineEvent::ShutdownComplete { clean, detail } => {
                    if clean {
                        self.log.info("Engine shut down cleanly.");
                    } else {
                        self.log.error(format!(
                            "Engine shut down with fault: {}",
                            detail.unwrap_or_default()
                        ));
                    }
                }
                EngineEvent::ActionDispatched {
                    run_gen,
                    action_index,
                } => {
                    self.stats.dispatched_count = self.stats.dispatched_count.saturating_add(1);
                    self.log.info(format!(
                        "Run #{run_gen}: dispatched action {}.",
                        action_index + 1
                    ));
                }
                EngineEvent::DispatchFailed {
                    run_gen,
                    action_index,
                    detail,
                } => {
                    self.stats.error_count = self.stats.error_count.saturating_add(1);
                    self.log.warn(format!(
                        "Run #{run_gen}: action {} failed: {detail}",
                        action_index + 1
                    ));
                }
            }
        }
        count
    }

    pub fn snapshot(&mut self) -> AppSnapshot {
        self.drain_events();
        let phase = self
            .engine
            .as_ref()
            .map_or(Phase::Idle, |e| e.state().phase);
        let actions = self
            .actions
            .iter()
            .enumerate()
            .map(|(i, item)| item.format_row(i))
            .collect();
        AppSnapshot {
            phase,
            active_run_gen: self.active_run_gen,
            status_text: format_status(phase),
            actions,
            log: self.log.entries(),
            can_undo: self.edit_history.can_undo(),
            can_redo: self.edit_history.can_redo(),
            stats: self.stats.clone(),
        }
    }

    /// Bounded shutdown of the engine thread. Safe to call multiple times.
    pub fn shutdown(&mut self, timeout: Duration) -> ShutdownResult {
        self.drain_events();
        let Some(engine) = self.engine.take() else {
            return ShutdownResult::Clean;
        };
        let res = engine.shutdown(timeout);
        match &res {
            ShutdownResult::Clean => self.log.info("Shutdown complete (clean)."),
            ShutdownResult::CleanWithFault { detail } => self.log.error(format!(
                "Shutdown complete with fault: {}",
                detail.clone().unwrap_or_default()
            )),
            ShutdownResult::ForcedExitTimeout => {
                self.log
                    .error("Shutdown timed out (forced exit; cleanup not guaranteed).");
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::mock::MockInput;
    use crate::scheduler::clock::MonotonicClock;
    use std::thread;
    use std::time::Instant;

    fn wait_phase(ctrl: &mut AppController, target: Phase) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            if ctrl.snapshot().phase == target {
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(ctrl.snapshot().phase, target);
    }

    #[test]
    fn start_pause_resume_stop_lifecycle_with_mock_input() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);
        assert!(ctrl.snapshot().status_text.contains("[IDLE]"));

        let g = ctrl.start().unwrap();
        assert_eq!(g, 1);
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.pause().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Paused);

        ctrl.resume().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn hotkey_conflict_blocks_start_and_logs_error() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let conflict_plan = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::F9)),
                Duration::from_secs(5),
            )
            .unwrap(),
        ])
        .unwrap();
        ctrl.set_plan(conflict_plan);

        let err = ctrl.start().unwrap_err();
        assert!(matches!(err, AppError::HotkeyConflict(_)));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);
        assert!(ctrl.log_text().contains("Emergency Stop"));
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn start_refused_when_emergency_stop_unavailable() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        ctrl.set_emergency_stop_available(
            false,
            Some("Emergency Stop hotkey (F9) is already used by another program.".to_string()),
        );
        let err = ctrl.start().unwrap_err();
        assert!(matches!(err, AppError::EmergencyStopUnavailable { .. }));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);
        assert!(ctrl.log_text().contains("Emergency Stop unavailable"));
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn toggle_hotkey_transitions_and_ignores_stopping_or_faulted() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));

        ctrl.handle_hotkey_event(ControlHotkeyRole::Toggle);
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.handle_hotkey_event(ControlHotkeyRole::Toggle);
        assert_eq!(ctrl.snapshot().phase, Phase::Paused);

        ctrl.handle_hotkey_event(ControlHotkeyRole::Toggle);
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        // Simulate Faulted phase; Toggle must be ignored.
        if let Some(control) = ctrl.control() {
            control.set_phase(Phase::Faulted);
        }
        ctrl.handle_hotkey_event(ControlHotkeyRole::Toggle);
        assert_eq!(ctrl.snapshot().phase, Phase::Faulted);

        if let Some(control) = ctrl.control() {
            control.set_phase(Phase::Stopping);
        }
        ctrl.handle_hotkey_event(ControlHotkeyRole::Toggle);
        assert_eq!(ctrl.snapshot().phase, Phase::Stopping);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn emergency_stop_hotkey_cancels_even_when_paused() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let run_gen = ctrl.start().unwrap();
        ctrl.pause().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Paused);

        ctrl.handle_hotkey_event(ControlHotkeyRole::EmergencyStop);
        wait_phase(&mut ctrl, Phase::Idle);
        assert!(ctrl.control().unwrap().snapshot().cancelled_gen >= run_gen);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn parse_action_fields_validates_keys_intervals_and_holds() {
        let ok = parse_action_fields("space", true, true, false, false, "2.5", "0.25").unwrap();
        assert!(ok.enabled);
        assert_eq!(ok.interval, Duration::from_millis(2500));
        assert_eq!(ok.hold, Duration::from_millis(250));
        assert_eq!(ok.summary(), "Ctrl+Shift+Space");

        assert!(parse_action_fields("NoSuchKey", false, false, false, false, "1", "0").is_err());
        assert!(parse_action_fields("A", false, false, false, false, "0", "0").is_err());
        assert!(parse_action_fields("A", false, false, false, false, "-1", "0").is_err());
        assert!(parse_action_fields("A", false, false, false, false, "NaN", "0").is_err());
        assert!(parse_action_fields("A", false, false, false, false, "inf", "0").is_err());
        assert!(parse_action_fields("A", false, false, false, false, "1", "4000").is_err());
    }

    #[test]
    fn parse_mouse_action_fields_validates_button_coords_and_bounds() {
        let current = parse_mouse_action_fields("right", false, "", "", true, "5", "0.2").unwrap();
        assert!(matches!(
            current.kind,
            EditableActionKind::Mouse {
                button: MouseButton::Right,
                position: MousePosition::Current,
                restore_cursor: false,
                ..
            }
        ));
        assert_eq!(current.interval, Duration::from_secs(5));
        assert_eq!(current.hold, Duration::from_millis(200));
        assert_eq!(
            current.format_row(2),
            "[ON] 3. Right click at current position (every 5s, hold 200ms)"
        );

        let fixed =
            parse_mouse_action_fields("Left", true, "-500", "300", false, "10", "0").unwrap();
        assert!(matches!(
            fixed.kind,
            EditableActionKind::Mouse {
                button: MouseButton::Left,
                position: MousePosition::Fixed { x: -500, y: 300 },
                restore_cursor: false,
                ..
            }
        ));
        assert_eq!(
            fixed.format_row(0),
            "[ON] 1. Left click at (-500, 300) (every 10s)"
        );

        assert!(parse_mouse_action_fields("Side", false, "", "", false, "1", "0").is_err());
        assert!(parse_mouse_action_fields("Left", true, "abc", "0", false, "1", "0").is_err());
        assert!(parse_mouse_action_fields("Left", true, "0", "xyz", false, "1", "0").is_err());
        assert!(parse_mouse_action_fields("Left", false, "", "", false, "0", "0").is_err());
        assert!(parse_mouse_action_fields("Left", false, "", "", false, "1", "4000").is_err());

        let m4 = parse_mouse_action_fields("Mouse 4", false, "", "", false, "2", "0").unwrap();
        assert!(matches!(
            m4.kind,
            EditableActionKind::Mouse {
                button: MouseButton::X1,
                ..
            }
        ));
        let x1 = parse_mouse_action_fields("x1", false, "", "", false, "2", "0").unwrap();
        assert_eq!(x1.kind, m4.kind);

        let m5 = parse_mouse_action_fields("Button 5", false, "", "", false, "2", "0").unwrap();
        assert!(matches!(
            m5.kind,
            EditableActionKind::Mouse {
                button: MouseButton::X2,
                ..
            }
        ));
        let x2 = parse_mouse_action_fields("X2", false, "", "", false, "2", "0").unwrap();
        assert_eq!(x2.kind, m5.kind);
    }

    #[test]
    fn interval_hmsms_parse_and_round_trip() {
        assert_eq!(
            parse_interval_hmsms("0", "0", "10", "0").unwrap(),
            Duration::from_secs(10)
        );
        assert_eq!(duration_to_hmsms(Duration::from_secs(10)), (0, 0, 10, 0));

        let d = parse_interval_hmsms("1", "2", "3", "450").unwrap();
        assert_eq!(d, Duration::from_millis(3_723_450));
        assert_eq!(duration_to_hmsms(d), (1, 2, 3, 450));

        assert!(parse_interval_hmsms("0", "0", "0", "0").is_err());
        assert!(parse_interval_hmsms("", "", "", "").is_err());
        assert!(parse_interval_hmsms("-1", "0", "0", "0").is_err());
        assert!(parse_interval_hmsms("0", "abc", "0", "0").is_err());

        let rel = parse_mouse_action_fields_with_mode(
            "Left",
            MousePosMode::Relative,
            "-12",
            "40",
            true,
            Duration::from_millis(500),
            "0",
        )
        .unwrap();
        assert!(matches!(
            rel.kind,
            EditableActionKind::Mouse {
                button: MouseButton::Left,
                position: MousePosition::Relative { dx: -12, dy: 40 },
                restore_cursor: false,
                ..
            }
        ));
        assert!(rel.format_row(0).contains("relative (-12, +40) px"));
    }

    #[test]
    fn trigger_validation_cycle_rejection_and_remove_adjustment() {
        assert_eq!(
            parse_trigger_fields(0, "", "").unwrap(),
            ActionTrigger::Interval
        );
        assert_eq!(
            parse_trigger_fields(1, "2", "50").unwrap(),
            ActionTrigger::Before {
                target_index: 1,
                delay: Duration::from_millis(50)
            }
        );
        assert_eq!(
            parse_trigger_fields(2, "1", "").unwrap(),
            ActionTrigger::After {
                target_index: 0,
                delay: Duration::ZERO
            }
        );
        assert!(parse_trigger_fields(1, "0", "0").is_err());
        assert!(parse_trigger_fields(2, "abc", "0").is_err());
        assert!(parse_trigger_fields(1, "1", "-5").is_err());

        // Self-reference rejected.
        assert!(
            validate_triggers(&[ActionTrigger::After {
                target_index: 0,
                delay: Duration::ZERO
            }])
            .is_err()
        );
        // Cycle 1 -> 2 -> 1 rejected.
        assert!(
            validate_triggers(&[
                ActionTrigger::After {
                    target_index: 1,
                    delay: Duration::ZERO
                },
                ActionTrigger::Before {
                    target_index: 0,
                    delay: Duration::ZERO
                },
            ])
            .is_err()
        );

        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        // Actions initially: #1 Space, #2 Enter. Add #3 after #2, #4 before #1.
        ctrl.add_action(
            EditableAction::keyboard(true, KeyChord::key(Key::A), Duration::ZERO, Duration::ZERO)
                .with_trigger(ActionTrigger::After {
                    target_index: 1,
                    delay: Duration::from_millis(100),
                }),
        )
        .unwrap();
        ctrl.add_action(
            EditableAction::keyboard(true, KeyChord::key(Key::B), Duration::ZERO, Duration::ZERO)
                .with_trigger(ActionTrigger::Before {
                    target_index: 0,
                    delay: Duration::from_millis(50),
                }),
        )
        .unwrap();
        assert!(ctrl.snapshot().actions[2].contains("after #2"));
        assert!(ctrl.snapshot().actions[3].contains("before #1"));

        // Removing #1 marks #4 (which targeted #1) as Broken (NOT Interval), and shifts #3's target 1 -> 0.
        ctrl.remove_action(0).unwrap();
        assert_eq!(
            ctrl.actions()[1].trigger,
            ActionTrigger::After {
                target_index: 0,
                delay: Duration::from_millis(100)
            }
        );
        assert_eq!(
            ctrl.actions()[2].trigger,
            ActionTrigger::Broken {
                deleted_target_1based: 1
            }
        );
        assert!(ctrl.snapshot().actions[2].contains("Broken link"));
        // Starting while an enabled Broken link exists must fail.
        assert!(matches!(ctrl.start(), Err(AppError::Validation(_))));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn action_crud_and_enabled_only_plan_rebuild() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        assert_eq!(ctrl.actions().len(), 2);

        let idx = ctrl
            .add_action(EditableAction::keyboard(
                true,
                KeyChord::key(Key::A),
                Duration::from_secs(5),
                Duration::from_millis(100),
            ))
            .unwrap();
        assert_eq!(idx, 2);
        assert!(ctrl.snapshot().actions[2].contains("[ON]"));

        assert!(!ctrl.toggle_action_enabled(0).unwrap());
        assert!(ctrl.snapshot().actions[0].contains("[OFF]"));

        ctrl.update_action(
            1,
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::B),
                Duration::from_secs(7),
                Duration::ZERO,
            ),
        )
        .unwrap();
        assert!(ctrl.snapshot().actions[1].contains("B"));

        ctrl.remove_action(2).unwrap();
        assert_eq!(ctrl.actions().len(), 2);

        // Disable remaining enabled action -> start() must refuse.
        assert!(!ctrl.toggle_action_enabled(1).unwrap());
        assert_eq!(ctrl.start().unwrap_err(), AppError::NoEnabledActions);

        // Re-enable -> edits blocked while Running and Paused.
        assert!(ctrl.toggle_action_enabled(1).unwrap());
        ctrl.start().unwrap();
        assert!(matches!(
            ctrl.remove_action(0).unwrap_err(),
            AppError::EditWhileRunning {
                phase: Phase::Running
            }
        ));
        ctrl.pause().unwrap();
        assert!(matches!(
            ctrl.toggle_action_enabled(0).unwrap_err(),
            AppError::EditWhileRunning {
                phase: Phase::Paused
            }
        ));

        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn attach_storage_persists_edits_and_protects_newer_schema() {
        use crate::profiles::StorageMode;
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("otto_p65_app_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let loc = StorageLocation {
            mode: StorageMode::Portable,
            dir: dir.clone(),
            config_path: dir.join("config.json"),
        };

        // First session: attach storage, add an action -> saved to disk.
        let mut c1 =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        c1.attach_storage(loc.clone());
        c1.add_action(EditableAction::keyboard(
            true,
            KeyChord::key(Key::Z),
            Duration::from_secs(12),
            Duration::ZERO,
        ))
        .unwrap();
        assert!(loc.config_path.exists());
        let exported = c1.export_active_profile_json();
        assert_eq!(c1.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);

        // Second session: loads saved edits and import never auto-starts automation.
        let mut c2 =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        c2.attach_storage(loc.clone());
        assert_eq!(c2.actions().len(), 3);
        let imported_id = c2.import_profile_from_json(&exported).unwrap();
        assert_ne!(imported_id, ProfileId("default".to_string()));
        assert_eq!(c2.snapshot().phase, Phase::Idle);
        assert_eq!(c2.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);

        // Third session: newer schema -> read-only, file untouched after edits.
        let future_json =
            r#"{"schema_version": 99, "active_profile_id": "default", "profiles": []}"#;
        fs::write(&loc.config_path, future_json).unwrap();
        let mut c3 =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        c3.attach_storage(loc.clone());
        assert!(c3.is_persistence_read_only());
        c3.add_action(EditableAction::keyboard(
            true,
            KeyChord::key(Key::X),
            Duration::from_secs(5),
            Duration::ZERO,
        ))
        .unwrap();
        assert_eq!(fs::read_to_string(&loc.config_path).unwrap(), future_json);
        assert_eq!(c3.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_change_stops_automation_on_invalid_or_query_error() {
        use crate::display::{
            DEFAULT_DPI, DisplayError, MockDisplayProvider, MonitorId, MonitorInfo, MonitorRect,
        };

        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let mon1 = MonitorInfo {
            id: MonitorId("\\\\.\\DISPLAY1".to_string()),
            bounds: MonitorRect {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
            },
            work_area: MonitorRect {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
            },
            is_primary: true,
            dpi_x: DEFAULT_DPI,
            dpi_y: DEFAULT_DPI,
        };
        let valid_provider = MockDisplayProvider::new(vec![mon1]);
        let target_on_2 = [MonitorTarget {
            monitor_id: MonitorId("\\\\.\\DISPLAY2".to_string()),
            rel_x: 10,
            rel_y: 10,
        }];

        // Valid case keeps automation running.
        ctrl.start().unwrap();
        assert_eq!(
            ctrl.handle_display_change(&valid_provider, &[]),
            TopologyStatus::Valid
        );
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        // Missing monitor stops active automation.
        let status = ctrl.handle_display_change(&valid_provider, &target_on_2);
        assert!(matches!(status, TopologyStatus::Invalid { .. }));
        wait_phase(&mut ctrl, Phase::Idle);

        // Provider failure also stops active automation safely.
        ctrl.start().unwrap();
        let failing = MockDisplayProvider::failing(DisplayError::EnumerationFailed {
            detail: "no dc".to_string(),
        });
        let status = ctrl.handle_display_change(&failing, &[]);
        assert!(matches!(status, TopologyStatus::QueryFailed { .. }));
        wait_phase(&mut ctrl, Phase::Idle);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn power_and_session_events_stop_safely_and_never_auto_restart() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));

        // Suspend while Idle is a safe no-op.
        ctrl.handle_system_event(SystemPowerEvent::Suspend);
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        // Suspend stops active Running automation.
        ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        ctrl.handle_system_event(SystemPowerEvent::Suspend);
        wait_phase(&mut ctrl, Phase::Idle);
        assert!(ctrl.log_text().contains("System suspending"));

        // Resume never auto-restarts.
        ctrl.handle_system_event(SystemPowerEvent::Resume);
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        // SessionLock stops active Paused automation.
        ctrl.start().unwrap();
        ctrl.pause().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Paused);
        ctrl.handle_system_event(SystemPowerEvent::SessionLock);
        wait_phase(&mut ctrl, Phase::Idle);
        assert!(ctrl.log_text().contains("Session locked"));

        // SessionUnlock never auto-restarts.
        ctrl.handle_system_event(SystemPowerEvent::SessionUnlock);
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn profile_switching_crud_and_idle_guard() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let default_id = ctrl.profiles().active_profile_id.clone();

        let p2 = ctrl.create_profile("Profile 2").unwrap();
        assert_eq!(ctrl.profiles().active_profile_id, p2);
        assert_eq!(ctrl.profiles().profiles.len(), 2);

        // Switching blocked while running.
        ctrl.start().unwrap();
        assert!(matches!(
            ctrl.select_profile(&default_id).unwrap_err(),
            AppError::EditWhileRunning {
                phase: Phase::Running
            }
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);

        ctrl.select_profile(&default_id).unwrap();
        assert_eq!(ctrl.profiles().active_profile_id, default_id);

        ctrl.select_profile(&p2).unwrap();
        ctrl.delete_active_profile().unwrap();
        assert_eq!(ctrl.profiles().profiles.len(), 1);
        assert_eq!(ctrl.profiles().active_profile_id, default_id);

        // Deleting last remaining profile fails.
        assert!(matches!(
            ctrl.delete_active_profile().unwrap_err(),
            AppError::Profile(ProfileError::CannotDeleteLastProfile)
        ));

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn next_unused_profile_name_avoids_collisions_case_insensitively() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        assert_eq!(ctrl.next_unused_profile_name(), "Profile 1");

        let _ = ctrl.create_profile("profile 2").unwrap();
        assert_eq!(ctrl.next_unused_profile_name(), "Profile 1");

        let _ = ctrl.create_profile("Profile 1").unwrap();
        assert_eq!(ctrl.next_unused_profile_name(), "Profile 3");

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn rename_active_profile_validates_and_respects_idle_guard() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let _ = ctrl.create_profile("Work").unwrap();

        assert!(matches!(
            ctrl.rename_active_profile("   ").unwrap_err(),
            AppError::Profile(ProfileError::EmptyName)
        ));
        assert!(matches!(
            ctrl.rename_active_profile("default").unwrap_err(),
            AppError::Profile(ProfileError::DuplicateName { .. })
        ));

        ctrl.rename_active_profile("  Gaming  ").unwrap();
        assert_eq!(ctrl.profiles().active_profile().name, "Gaming");

        ctrl.start().unwrap();
        assert!(matches!(
            ctrl.rename_active_profile("Blocked").unwrap_err(),
            AppError::EditWhileRunning {
                phase: Phase::Running
            }
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn standalone_modifier_and_right_side_modifier_chord_parsing() {
        let solo = parse_action_fields_with_modifiers(
            STANDALONE_MODIFIER_KEY_LABEL,
            &[Modifier::RightShift],
            Duration::from_secs(2),
            "0",
        )
        .unwrap();
        assert_eq!(
            solo.kind,
            EditableActionKind::Keyboard {
                chord: KeyChord::modifier(Modifier::RightShift),
            }
        );

        assert!(
            parse_action_fields_with_modifiers(
                STANDALONE_MODIFIER_KEY_LABEL,
                &[],
                Duration::from_secs(1),
                "0"
            )
            .is_err()
        );
        assert!(
            parse_action_fields_with_modifiers(
                STANDALONE_MODIFIER_KEY_LABEL,
                &[Modifier::LeftCtrl, Modifier::RightShift],
                Duration::from_secs(1),
                "0"
            )
            .is_err()
        );

        let right_chord = parse_action_fields_with_modifiers(
            "Delete",
            &[Modifier::RightCtrl, Modifier::RightAlt],
            Duration::from_secs(5),
            "0",
        )
        .unwrap();
        assert_eq!(
            right_chord.kind,
            EditableActionKind::Keyboard {
                chord: KeyChord::new(&[Modifier::RightCtrl, Modifier::RightAlt], Key::Delete)
                    .unwrap(),
            }
        );
    }

    #[test]
    fn sequence_mode_starts_and_completes_cleanly_to_idle() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        ctrl.set_plan(
            IntervalPlan::new(vec![
                IntervalAction::keyboard(
                    0,
                    KeyboardAction::press(KeyChord::key(Key::A)),
                    Duration::from_millis(5),
                )
                .unwrap(),
                IntervalAction::keyboard(
                    1,
                    KeyboardAction::press(KeyChord::key(Key::B)),
                    Duration::from_millis(5),
                )
                .unwrap(),
            ])
            .unwrap(),
        );
        ctrl.set_mode(RunMode::Sequence).unwrap();
        assert_eq!(ctrl.mode(), RunMode::Sequence);
        let _ = ctrl.start().unwrap();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn scheduled_mode_validates_and_starts_cleanly() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        ctrl.set_mode(RunMode::Scheduled).unwrap();
        assert_eq!(ctrl.mode(), RunMode::Scheduled);

        // Disabling all actions blocks start.
        assert!(!ctrl.toggle_action_enabled(0).unwrap());
        assert!(!ctrl.toggle_action_enabled(1).unwrap());
        assert_eq!(ctrl.start().unwrap_err(), AppError::NoEnabledActions);

        // Re-enable one conflicting action (F9) -> hotkey conflict blocks start.
        assert!(ctrl.toggle_action_enabled(0).unwrap());
        ctrl.update_action(
            0,
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::F9),
                Duration::from_secs(5),
                Duration::ZERO,
            ),
        )
        .unwrap();
        assert!(matches!(
            ctrl.start().unwrap_err(),
            AppError::HotkeyConflict(_)
        ));

        // Fix key to Space -> starts cleanly and stops cleanly.
        ctrl.update_action(
            0,
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Space),
                Duration::from_secs(5),
                Duration::ZERO,
            ),
        )
        .unwrap();
        let _ = ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn parse_execution_options_validates_defaults_limits_and_flags() {
        let def = parse_execution_options("", "", "", false).unwrap();
        assert_eq!(def.start_countdown, Duration::ZERO);
        assert_eq!(def.max_executions, None);
        assert_eq!(def.max_duration, None);
        assert!(!def.immediate_first);
        assert!(def.target_rule.is_none());
        assert!(def.foreground_provider.is_none());
        let opts = parse_execution_options("3", "5", "60", true).unwrap();
        assert_eq!(opts.start_countdown, Duration::from_secs(3));
        assert_eq!(opts.max_executions, Some(5));
        assert_eq!(opts.max_duration, Some(Duration::from_secs(60)));
        assert!(opts.immediate_first);

        assert!(parse_execution_options("-1", "", "", false).is_err());
        assert!(parse_execution_options("", "0", "", false).is_err());
        assert!(parse_execution_options("", "abc", "", false).is_err());
        assert!(parse_execution_options("", "", "0", false).is_err());
        assert!(parse_execution_options("", "", "-5", false).is_err());
    }

    #[test]
    fn parse_scroll_action_fields_validates_direction_and_amount() {
        let up =
            parse_scroll_action_fields(0, "120", Duration::from_secs(1), ActionTrigger::Interval)
                .unwrap();
        assert_eq!(
            up.kind,
            EditableActionKind::Scroll {
                vertical: true,
                delta: 120
            }
        );
        assert!(up.format_row(0).contains("Scroll Up (120)"));

        let down =
            parse_scroll_action_fields(1, "240", Duration::from_secs(1), ActionTrigger::Interval)
                .unwrap();
        assert!(down.format_row(0).contains("Scroll Down (-240)"));

        let right =
            parse_scroll_action_fields(2, "120", Duration::from_secs(1), ActionTrigger::Interval)
                .unwrap();
        assert!(right.format_row(0).contains("Scroll Right (120)"));

        let left =
            parse_scroll_action_fields(3, "120", Duration::from_secs(1), ActionTrigger::Interval)
                .unwrap();
        assert!(left.format_row(0).contains("Scroll Left (-120)"));

        assert!(
            parse_scroll_action_fields(0, "0", Duration::from_secs(1), ActionTrigger::Interval)
                .is_err()
        );
        assert!(
            parse_scroll_action_fields(0, "-120", Duration::from_secs(1), ActionTrigger::Interval)
                .is_err()
        );
        assert!(
            parse_scroll_action_fields(0, "99999", Duration::from_secs(1), ActionTrigger::Interval)
                .is_err()
        );
    }

    #[test]
    fn type_text_summary_and_row_never_leak_text_content() {
        let secret = "secret-password";
        let action =
            parse_type_text_action_fields(secret, Duration::from_secs(2), ActionTrigger::Interval)
                .unwrap();
        let summary = action.summary();
        let row = action.format_row(0);
        assert!(!summary.contains(secret));
        assert!(summary.contains("15 chars"));
        assert!(!row.contains(secret));
        assert!(row.contains("15 chars"));

        assert!(
            parse_type_text_action_fields("", Duration::from_secs(1), ActionTrigger::Interval)
                .is_err()
        );
    }

    #[test]
    fn test_action_runs_selected_action_once_and_returns_idle() {
        use crate::input::event::InputEvent;
        use crate::input::sink::{DispatchError, InputSink};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingSink {
            batches: Arc<AtomicUsize>,
        }

        impl InputSink for CountingSink {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                if !events.is_empty() {
                    self.batches.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        let batches = Arc::new(AtomicUsize::new(0));
        let mut ctrl = AppController::new_with_sink(
            Box::new(CountingSink {
                batches: Arc::clone(&batches),
            }),
            Box::new(MonotonicClock),
        );

        // Disable the first action and verify `test_action` still executes it once.
        assert!(!ctrl.toggle_action_enabled(0).unwrap());
        let g = ctrl.test_action(0).unwrap();
        assert_eq!(g, 1);
        wait_phase(&mut ctrl, Phase::Idle);
        // One key press = 1 down + 1 up batch (or 2 single-event batches depending on engine).
        let dispatched_after_test = batches.load(Ordering::SeqCst);
        assert!(dispatched_after_test >= 1);
        assert!(ctrl.log_text().contains("Testing action #1 once."));

        // Invalid index is rejected.
        let err = ctrl.test_action(99).unwrap_err();
        assert!(matches!(err, AppError::InvalidActionIndex { index: 99 }));

        // Refuses while Running.
        assert!(ctrl.toggle_action_enabled(0).unwrap());
        let _run_gen = ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        let err = ctrl.test_action(0).unwrap_err();
        assert!(matches!(
            err,
            AppError::EditWhileRunning {
                phase: Phase::Running
            }
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);

        // Hotkey conflict is rejected.
        let idx = ctrl
            .add_action(EditableAction::keyboard(
                true,
                KeyChord::key(Key::F9),
                Duration::from_secs(5),
                Duration::ZERO,
            ))
            .unwrap();
        let err = ctrl.test_action(idx).unwrap_err();
        assert!(matches!(err, AppError::HotkeyConflict(_)));

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn duplicate_action_inserts_clone_and_shifts_chain_targets() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        ctrl.set_plan(IntervalPlan::new(vec![]).unwrap());
        let a0 = ctrl
            .add_action(
                EditableAction::keyboard(
                    true,
                    KeyChord::key(Key::A),
                    Duration::from_secs(1),
                    Duration::ZERO,
                )
                .with_name(Some("Open menu".to_string())),
            )
            .unwrap();
        let _a1 = ctrl
            .add_action(
                EditableAction::keyboard(
                    true,
                    KeyChord::key(Key::B),
                    Duration::from_secs(2),
                    Duration::ZERO,
                )
                .with_trigger(ActionTrigger::After {
                    target_index: 0,
                    delay: Duration::from_millis(50),
                }),
            )
            .unwrap();
        let _a2 = ctrl
            .add_action(EditableAction::keyboard(
                true,
                KeyChord::key(Key::C),
                Duration::from_secs(3),
                Duration::ZERO,
            ))
            .unwrap();
        let _a3 = ctrl
            .add_action(
                EditableAction::keyboard(
                    true,
                    KeyChord::key(Key::D),
                    Duration::from_secs(4),
                    Duration::ZERO,
                )
                .with_trigger(ActionTrigger::Before {
                    target_index: 2,
                    delay: Duration::from_millis(100),
                }),
            )
            .unwrap();

        let dup_idx = ctrl.duplicate_action(a0).unwrap();
        assert_eq!(dup_idx, 1);
        assert_eq!(ctrl.actions().len(), 5);
        assert_eq!(ctrl.actions()[0].name.as_deref(), Some("Open menu"));
        assert!(ctrl.actions()[0].format_row(0).contains("Open menu — "));
        assert_eq!(ctrl.actions()[1].name.as_deref(), Some("Open menu (copy)"));
        // Action originally at index 1 (now 2) still points to 0.
        assert_eq!(
            ctrl.actions()[2].trigger,
            ActionTrigger::After {
                target_index: 0,
                delay: Duration::from_millis(50),
            }
        );
        // Action originally at index 3 (now 4) shifted from target 2 -> target 3.
        assert_eq!(
            ctrl.actions()[4].trigger,
            ActionTrigger::Before {
                target_index: 3,
                delay: Duration::from_millis(100),
            }
        );

        // Named TypeText still redacts text content from row & summary.
        let tt = EditableAction::type_text(true, "top-secret", Duration::from_secs(1))
            .with_name(Some("Paste note".to_string()));
        assert!(
            tt.format_row(0)
                .contains("Paste note — Type text (10 chars)")
        );
        assert!(!tt.format_row(0).contains("top-secret"));
        assert!(!tt.summary().contains("top-secret"));

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn move_action_up_and_down_swap_and_remap_chain_targets() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        ctrl.set_plan(IntervalPlan::new(vec![]).unwrap());
        ctrl.add_action(
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::A),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_name(Some("First".to_string())),
        )
        .unwrap();
        ctrl.add_action(
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::B),
                Duration::from_secs(2),
                Duration::ZERO,
            )
            .with_name(Some("Second".to_string()))
            .with_trigger(ActionTrigger::Before {
                target_index: 0,
                delay: Duration::from_millis(20),
            }),
        )
        .unwrap();
        ctrl.add_action(
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::C),
                Duration::from_secs(3),
                Duration::ZERO,
            )
            .with_name(Some("Third".to_string()))
            .with_trigger(ActionTrigger::After {
                target_index: 1,
                delay: Duration::from_millis(30),
            }),
        )
        .unwrap();

        // Bounds no-ops.
        assert_eq!(ctrl.move_action_up(0).unwrap(), 0);
        assert_eq!(ctrl.move_action_down(2).unwrap(), 2);

        // Move index 1 ("Second") up to 0 -> swaps 0 & 1 and remaps 0 <-> 1.
        assert_eq!(ctrl.move_action_up(1).unwrap(), 0);
        assert_eq!(ctrl.actions()[0].name.as_deref(), Some("Second"));
        assert_eq!(ctrl.actions()[1].name.as_deref(), Some("First"));
        assert_eq!(
            ctrl.actions()[0].trigger,
            ActionTrigger::Before {
                target_index: 1,
                delay: Duration::from_millis(20),
            }
        );
        assert_eq!(
            ctrl.actions()[2].trigger,
            ActionTrigger::After {
                target_index: 0,
                delay: Duration::from_millis(30),
            }
        );

        // Move index 0 ("Second") back down to 1 -> restores 0 <-> 1.
        assert_eq!(ctrl.move_action_down(0).unwrap(), 1);
        assert_eq!(ctrl.actions()[0].name.as_deref(), Some("First"));
        assert_eq!(ctrl.actions()[1].name.as_deref(), Some("Second"));
        assert_eq!(
            ctrl.actions()[1].trigger,
            ActionTrigger::Before {
                target_index: 0,
                delay: Duration::from_millis(20),
            }
        );
        assert_eq!(
            ctrl.actions()[2].trigger,
            ActionTrigger::After {
                target_index: 1,
                delay: Duration::from_millis(30),
            }
        );

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn create_profile_from_template_respects_idle_and_never_auto_starts() {
        use crate::profiles::ProfileTemplate;

        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let id = ctrl
            .create_profile_from_template(ProfileTemplate::KeepActive)
            .unwrap();
        assert_eq!(ctrl.profiles().active_profile_id, id);
        assert_eq!(ctrl.profiles().active_profile().name, "Keep Active");
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        // Creating the same template again disambiguates cleanly.
        let id2 = ctrl
            .create_profile_from_template(ProfileTemplate::KeepActive)
            .unwrap();
        assert_ne!(id, id2);
        assert_eq!(ctrl.profiles().active_profile().name, "Keep Active (2)");
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        // Duplicate active profile also works while Idle and stays Idle.
        let dup_id = ctrl.duplicate_active_profile().unwrap();
        assert_eq!(ctrl.profiles().active_profile_id, dup_id);
        assert_eq!(
            ctrl.profiles().active_profile().name,
            "Keep Active (2) (copy)"
        );
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);

        // While Running, both are refused.
        let _run_gen = ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        assert!(matches!(
            ctrl.create_profile_from_template(ProfileTemplate::DashboardRefresh),
            Err(AppError::EditWhileRunning {
                phase: Phase::Running
            })
        ));
        assert!(matches!(
            ctrl.duplicate_active_profile(),
            Err(AppError::EditWhileRunning {
                phase: Phase::Running
            })
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn undo_redo_across_action_edits_clears_on_profile_switch_and_rejects_when_running() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let initial_len = ctrl.actions().len();
        assert!(!ctrl.can_undo());
        assert!(!ctrl.can_redo());

        // Add -> Undo -> Redo.
        let idx = ctrl
            .add_action(EditableAction::keyboard(
                true,
                KeyChord::key(Key::K),
                Duration::from_secs(2),
                Duration::ZERO,
            ))
            .unwrap();
        assert_eq!(ctrl.actions().len(), initial_len + 1);
        assert!(ctrl.can_undo());
        assert!(ctrl.undo().unwrap());
        assert_eq!(ctrl.actions().len(), initial_len);
        assert!(ctrl.can_redo());
        assert!(ctrl.redo().unwrap());
        assert_eq!(ctrl.actions().len(), initial_len + 1);

        // Update -> Undo.
        ctrl.update_action(
            idx,
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::L),
                Duration::from_secs(3),
                Duration::ZERO,
            )
            .with_name(Some("Renamed".to_string())),
        )
        .unwrap();
        assert_eq!(ctrl.actions()[idx].name.as_deref(), Some("Renamed"));
        assert!(!ctrl.can_redo()); // cleared by new edit
        assert!(ctrl.undo().unwrap());
        assert_eq!(ctrl.actions()[idx].name, None);

        // Remove -> Undo.
        ctrl.remove_action(idx).unwrap();
        assert_eq!(ctrl.actions().len(), initial_len);
        assert!(ctrl.undo().unwrap());
        assert_eq!(ctrl.actions().len(), initial_len + 1);

        // Profile switch clears history.
        let p2 = ctrl.create_profile("Second").unwrap();
        assert!(!ctrl.can_undo());
        assert!(!ctrl.can_redo());
        assert!(!ctrl.undo().unwrap());

        // Rejected while Running.
        let _ = ctrl.select_profile(&p2);
        let _run_gen = ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        assert!(matches!(
            ctrl.undo(),
            Err(AppError::EditWhileRunning {
                phase: Phase::Running
            })
        ));
        assert!(matches!(
            ctrl.redo(),
            Err(AppError::EditWhileRunning {
                phase: Phase::Running
            })
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn update_hotkey_binding_validates_uniqueness_action_conflicts_and_idle() {
        use crate::hotkeys::conflict::HotkeyModifiers;

        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));

        // Duplicate binding (Toggle == EmergencyStop F9) rejected.
        let err = ctrl
            .update_hotkey_binding(ControlHotkeyRole::Toggle, Key::F9, HotkeyModifiers::NONE)
            .unwrap_err();
        assert!(matches!(err, AppError::HotkeyConflict(_)));
        assert_eq!(ctrl.hotkey_label(ControlHotkeyRole::Toggle), "F8");

        // Conflict with an enabled keyboard action (Space) rejected.
        let err = ctrl
            .update_hotkey_binding(
                ControlHotkeyRole::EmergencyStop,
                Key::Space,
                HotkeyModifiers::NONE,
            )
            .unwrap_err();
        assert!(matches!(err, AppError::HotkeyConflict(_)));
        assert_eq!(ctrl.hotkey_label(ControlHotkeyRole::EmergencyStop), "F9");

        // Succeeds cleanly when Idle with unique non-conflicting binding.
        let updated = ctrl
            .update_hotkey_binding(
                ControlHotkeyRole::Toggle,
                Key::F7,
                HotkeyModifiers {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    win: false,
                },
            )
            .unwrap();
        assert_eq!(updated.len(), 2);
        assert_eq!(ctrl.hotkey_label(ControlHotkeyRole::Toggle), "Ctrl+F7");

        // Rejected while Running.
        let _run_gen = ctrl.start().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        let err = ctrl
            .update_hotkey_binding(
                ControlHotkeyRole::EmergencyStop,
                Key::F10,
                HotkeyModifiers::NONE,
            )
            .unwrap_err();
        assert!(matches!(
            err,
            AppError::EditWhileRunning {
                phase: Phase::Running
            }
        ));
        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn execution_stats_track_dispatches_errors_and_stop_reason() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        assert_eq!(ctrl.snapshot().stats.dispatched_count, 0);
        assert_eq!(ctrl.snapshot().stats.error_count, 0);

        // Single-action test run dispatches once and stops cleanly.
        let _g1 = ctrl.test_action(0).unwrap();
        wait_phase(&mut ctrl, Phase::Idle);
        let snap1 = ctrl.snapshot();
        assert_eq!(snap1.stats.dispatched_count, 1);
        assert_eq!(snap1.stats.error_count, 0);
        assert_eq!(
            snap1.stats.last_stop_reason.as_deref(),
            Some("Stopped cleanly")
        );
        let summary = snap1.stats.format_summary();
        assert!(summary.contains("Dispatched: 1"));
        assert!(summary.contains("Errors: 0"));
        assert!(summary.contains("Last stop: Stopped cleanly"));
        assert!(!summary.to_ascii_lowercase().contains("processed"));

        // Second run resets counts cleanly.
        let _g2 = ctrl.test_action(0).unwrap();
        wait_phase(&mut ctrl, Phase::Idle);
        let snap2 = ctrl.snapshot();
        assert_eq!(snap2.stats.dispatched_count, 1);
        assert_eq!(snap2.stats.error_count, 0);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn parse_schedule_time_hms_validates_ranges_and_format() {
        assert_eq!(parse_schedule_time_hms("09:30:05").unwrap(), (9, 30, 5));
        assert_eq!(parse_schedule_time_hms("00:00:00").unwrap(), (0, 0, 0));
        assert_eq!(parse_schedule_time_hms(" 23:59:59 ").unwrap(), (23, 59, 59));

        assert!(parse_schedule_time_hms("24:00:00").is_err());
        assert!(parse_schedule_time_hms("12:60:00").is_err());
        assert!(parse_schedule_time_hms("12:00:60").is_err());
        assert!(parse_schedule_time_hms("9:30:00").is_err());
        assert!(parse_schedule_time_hms("09:30").is_err());
        assert!(parse_schedule_time_hms("ab:cd:ef").is_err());
    }

    #[test]
    fn parse_schedule_date_ymd_validates_leap_years_and_ranges() {
        assert_eq!(
            parse_schedule_date_ymd("2024-02-29").unwrap(),
            (2024, 2, 29)
        );
        assert_eq!(
            parse_schedule_date_ymd("2000-02-29").unwrap(),
            (2000, 2, 29)
        );
        assert_eq!(
            parse_schedule_date_ymd("2026-12-31").unwrap(),
            (2026, 12, 31)
        );

        assert!(parse_schedule_date_ymd("2025-02-29").is_err());
        assert!(parse_schedule_date_ymd("1900-02-29").is_err());
        assert!(parse_schedule_date_ymd("2026-04-31").is_err());
        assert!(parse_schedule_date_ymd("2026-13-01").is_err());
        assert!(parse_schedule_date_ymd("2026-00-10").is_err());
        assert!(parse_schedule_date_ymd("2026-1-01").is_err());
        assert!(parse_schedule_date_ymd("not-a-date").is_err());

        let once = parse_schedule_plan_fields(2, "08:15:30", "2026-06-15").unwrap();
        assert!(once.enabled);
        assert_eq!(
            once.recurrence,
            ScheduleRecurrence::Once {
                at: LocalDateTime::new(2026, 6, 15, 8, 15, 30).unwrap()
            }
        );
    }

    #[test]
    fn parse_sequence_repeat_fields_validates_modes_and_counts() {
        assert_eq!(
            parse_sequence_repeat_fields(0, "").unwrap(),
            SequenceRepeat::Infinite
        );
        assert_eq!(
            parse_sequence_repeat_fields(1, "").unwrap(),
            SequenceRepeat::Once
        );
        assert_eq!(
            parse_sequence_repeat_fields(2, " 5 ").unwrap(),
            SequenceRepeat::Count(5)
        );
        assert!(parse_sequence_repeat_fields(2, "0").is_err());
        assert!(parse_sequence_repeat_fields(2, "-1").is_err());
        assert!(parse_sequence_repeat_fields(2, "abc").is_err());
        assert!(parse_sequence_repeat_fields(2, "").is_err());
        assert!(parse_sequence_repeat_fields(9, "1").is_err());
    }

    #[test]
    fn parse_mouse_drag_validates_coords_and_duration_cap() {
        let a = parse_mouse_drag_action_fields(
            "Left",
            "100",
            "200",
            "400",
            "250",
            "300",
            true,
            Duration::from_secs(2),
            ActionTrigger::Interval,
        )
        .unwrap();
        assert_eq!(a.summary(), "Left drag (100,200) -> (400,250) 300ms");
        assert!(
            parse_mouse_drag_action_fields(
                "Left",
                "100",
                "200",
                "400",
                "250",
                "999999",
                false,
                Duration::from_secs(2),
                ActionTrigger::Interval,
            )
            .is_err()
        );
        assert!(
            parse_mouse_drag_action_fields(
                "Left",
                "bad",
                "200",
                "400",
                "250",
                "300",
                false,
                Duration::from_secs(2),
                ActionTrigger::Interval,
            )
            .is_err()
        );
    }

    #[test]
    fn action_ids_unique_on_add_duplicate_preserved_on_reorder_and_remove() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let a0 = ctrl
            .add_action(EditableAction::keyboard(
                true,
                KeyChord::key(Key::A),
                Duration::from_secs(1),
                Duration::ZERO,
            ))
            .unwrap();
        let id0 = ctrl.actions()[a0].id.clone();
        assert!(!id0.is_empty());

        let dup = ctrl.duplicate_action(a0).unwrap();
        let id_dup = ctrl.actions()[dup].id.clone();
        assert!(!id_dup.is_empty());
        assert_ne!(id0, id_dup);

        // Moving preserves each action's ActionId.
        let moved = ctrl.move_action_up(dup).unwrap();
        assert_eq!(ctrl.actions()[moved].id, id_dup);
        assert_eq!(ctrl.actions()[moved + 1].id, id0);

        // Removing an action leaves surviving IDs intact.
        ctrl.remove_action(moved).unwrap();
        assert_eq!(ctrl.actions()[moved].id, id0);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn profile_hotkey_conflicts_and_switch_guards() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let p1 = ctrl.profiles().active_profile_id.clone();
        let p2 = ctrl.create_profile("Gaming").unwrap();

        let hk_f8 = HotkeyBinding {
            role: ControlHotkeyRole::Toggle,
            key: Key::F8,
            modifiers: crate::hotkeys::conflict::HotkeyModifiers::NONE,
        };
        let hk_f9 = HotkeyBinding {
            role: ControlHotkeyRole::Toggle,
            key: Key::F9,
            modifiers: crate::hotkeys::conflict::HotkeyModifiers::NONE,
        };
        let hk_f6 = HotkeyBinding {
            role: ControlHotkeyRole::Toggle,
            key: Key::F6,
            modifiers: crate::hotkeys::conflict::HotkeyModifiers::NONE,
        };

        // Colliding with global Toggle (F8) or EmergencyStop (F9) is rejected.
        assert!(matches!(
            ctrl.set_profile_hotkey(&p1, Some(hk_f8)),
            Err(AppError::Profile(
                crate::profiles::ProfileError::HotkeyConflict { .. }
            ))
        ));
        assert!(matches!(
            ctrl.set_profile_hotkey(&p1, Some(hk_f9)),
            Err(AppError::Profile(
                crate::profiles::ProfileError::HotkeyConflict { .. }
            ))
        ));

        // Assigning F6 to p1 succeeds; assigning F6 to p2 is rejected as duplicate.
        ctrl.set_profile_hotkey(&p1, Some(hk_f6)).unwrap();
        assert!(matches!(
            ctrl.set_profile_hotkey(&p2, Some(hk_f6)),
            Err(AppError::Profile(
                crate::profiles::ProfileError::HotkeyConflict { .. }
            ))
        ));

        // Pressing p1's hotkey while Idle switches from p2 back to p1.
        assert_eq!(ctrl.profiles().active_profile_id, p2);
        let p1_idx = ctrl
            .profiles()
            .profiles
            .iter()
            .position(|p| p.id == p1)
            .unwrap();
        assert!(ctrl.handle_profile_hotkey(p1_idx));
        assert_eq!(ctrl.profiles().active_profile_id, p1);
        assert!(ctrl.snapshot().log.iter().any(|e| {
            e.message
                .contains("Switched to profile 'Default' via hotkey.")
        }));

        // Pressing p2's hotkey while Running refuses cleanly without interrupting the run.
        let p2_idx = ctrl
            .profiles()
            .profiles
            .iter()
            .position(|p| p.id == p2)
            .unwrap();
        ctrl.start().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while ctrl.snapshot().phase != Phase::Running && std::time::Instant::now() < deadline {
            ctrl.drain_events();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(ctrl.snapshot().phase, Phase::Running);
        assert!(!ctrl.handle_profile_hotkey(p2_idx));
        assert_eq!(ctrl.profiles().active_profile_id, p1);
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.stop();
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn per_profile_target_rule_swaps_duplicates_and_matches_window() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let p1 = ctrl.profiles().active_profile_id.clone();

        let notepad_rule = TargetWindowRule {
            title_contains: None,
            process_name: Some("notepad.exe".to_string()),
            on_focus_loss: crate::display::FocusLossPolicy::Pause,
            stop_on_close: true,
        };
        ctrl.set_target_rule(Some(notepad_rule.clone())).unwrap();
        assert_eq!(ctrl.target_rule(), Some(&notepad_rule));

        // New profile starts with no target rule; switching clears active rule.
        let p2 = ctrl.create_profile("Browser").unwrap();
        assert_eq!(ctrl.target_rule(), None);

        let chrome_rule = TargetWindowRule {
            title_contains: Some("docs".to_string()),
            process_name: Some("chrome.exe".to_string()),
            on_focus_loss: crate::display::FocusLossPolicy::Skip,
            stop_on_close: false,
        };
        ctrl.set_target_rule(Some(chrome_rule.clone())).unwrap();

        // Switching back to p1 restores notepad_rule.
        ctrl.select_profile(&p1).unwrap();
        assert_eq!(ctrl.target_rule(), Some(&notepad_rule));

        // Duplicating p1 preserves notepad_rule on the copy.
        let _copy_id = ctrl.duplicate_active_profile().unwrap();
        assert_eq!(ctrl.target_rule(), Some(&notepad_rule));

        // find_matching_profile_for_window returns first matching index or None.
        let rect = crate::display::MonitorRect {
            left: 0,
            top: 0,
            width: 800,
            height: 600,
        };
        let notepad_win = crate::display::ForegroundWindowInfo {
            title: "Untitled".to_string(),
            process_name: Some("notepad.exe".to_string()),
            rect,
        };
        let chrome_win = crate::display::ForegroundWindowInfo {
            title: "Otto Docs".to_string(),
            process_name: Some("chrome.exe".to_string()),
            rect,
        };
        let other_win = crate::display::ForegroundWindowInfo {
            title: "Terminal".to_string(),
            process_name: Some("wt.exe".to_string()),
            rect,
        };
        assert_eq!(ctrl.find_matching_profile_for_window(&notepad_win), Some(0));
        let p2_idx = ctrl
            .profiles()
            .profiles
            .iter()
            .position(|p| p.id == p2)
            .unwrap();
        assert_eq!(
            ctrl.find_matching_profile_for_window(&chrome_win),
            Some(p2_idx)
        );
        assert_eq!(ctrl.find_matching_profile_for_window(&other_win), None);

        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }
}
