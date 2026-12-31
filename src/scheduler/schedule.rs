#![forbid(unsafe_code)]
//! Pure, deterministic calendar scheduling (Once, Daily, Weekdays) with zero external crates.
//!
//! All evaluation functions take an explicit `now: &LocalDateTime` and never read the
//! system clock, making DST transitions, leap years, sleep/wake jumps, and backward clock
//! adjustments completely deterministic and unit-testable.

use std::fmt;

/// Day of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const fn is_weekday(self) -> bool {
        matches!(
            self,
            Weekday::Mon | Weekday::Tue | Weekday::Wed | Weekday::Thu | Weekday::Fri
        )
    }

    /// Bitmask value (`bit 0 = Mon` .. `bit 6 = Sun`).
    pub const fn bit(self) -> u8 {
        match self {
            Weekday::Mon => 1 << 0,
            Weekday::Tue => 1 << 1,
            Weekday::Wed => 1 << 2,
            Weekday::Thu => 1 << 3,
            Weekday::Fri => 1 << 4,
            Weekday::Sat => 1 << 5,
            Weekday::Sun => 1 << 6,
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        }
    }
}

/// All weekdays in Monday-first order.
pub const ALL_WEEKDAYS: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

/// Formats a weekday bitmask (`0x01..=0x7F`) as e.g. `"Mon,Wed,Fri"`.
pub fn format_weekday_mask(mask: u8) -> String {
    let parts: Vec<&str> = ALL_WEEKDAYS
        .iter()
        .filter(|d| (mask & d.bit()) != 0)
        .map(|d| d.short_name())
        .collect();
    parts.join(",")
}

/// Parses a weekday bitmask from comma-separated names (`"Mon,Wed,Fri"`), compact letters
/// (`"MWF"`, `"MTWRFSU"`), or 1-based numbers (`"1,3,5"` where 1=Mon, 7=Sun).
pub fn parse_weekday_mask(raw: &str) -> Result<u8, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter at least one weekday (e.g. Mon,Wed,Fri or MWF).".to_string());
    }
    let mut mask = 0u8;
    if trimmed.contains(',') || trimmed.contains(' ') {
        for token in trimmed.split([',', ' ']).filter(|s| !s.is_empty()) {
            let bit = match token.to_ascii_lowercase().as_str() {
                "mon" | "monday" | "m" | "1" => Weekday::Mon.bit(),
                "tue" | "tues" | "tuesday" | "t" | "2" => Weekday::Tue.bit(),
                "wed" | "wednesday" | "w" | "3" => Weekday::Wed.bit(),
                "thu" | "thur" | "thurs" | "thursday" | "r" | "4" => Weekday::Thu.bit(),
                "fri" | "friday" | "f" | "5" => Weekday::Fri.bit(),
                "sat" | "saturday" | "s" | "6" => Weekday::Sat.bit(),
                "sun" | "sunday" | "u" | "7" => Weekday::Sun.bit(),
                other => {
                    return Err(format!(
                        "Unknown weekday '{other}' (use Mon,Tue,Wed,Thu,Fri,Sat,Sun or MWF)."
                    ));
                }
            };
            mask |= bit;
        }
    } else if let Some(bit) = match trimmed.to_ascii_lowercase().as_str() {
        "mon" | "monday" | "1" => Some(Weekday::Mon.bit()),
        "tue" | "tues" | "tuesday" | "2" => Some(Weekday::Tue.bit()),
        "wed" | "wednesday" | "3" => Some(Weekday::Wed.bit()),
        "thu" | "thur" | "thurs" | "thursday" | "4" => Some(Weekday::Thu.bit()),
        "fri" | "friday" | "5" => Some(Weekday::Fri.bit()),
        "sat" | "saturday" | "6" => Some(Weekday::Sat.bit()),
        "sun" | "sunday" | "7" => Some(Weekday::Sun.bit()),
        _ => None,
    } {
        mask |= bit;
    } else {
        for ch in trimmed.chars() {
            let bit = match ch.to_ascii_uppercase() {
                'M' => Weekday::Mon.bit(),
                'T' => Weekday::Tue.bit(),
                'W' => Weekday::Wed.bit(),
                'R' => Weekday::Thu.bit(),
                'F' => Weekday::Fri.bit(),
                'S' => Weekday::Sat.bit(),
                'U' => Weekday::Sun.bit(),
                other => {
                    return Err(format!(
                        "Unknown weekday code '{other}' (use M,T,W,R,F,S,U or Mon,Wed,Fri)."
                    ));
                }
            };
            mask |= bit;
        }
    }
    if mask == 0 {
        return Err("Select at least one weekday.".to_string());
    }
    Ok(mask)
}

/// Parses a comma-separated list of `HH:MM:SS` times, sorted and deduplicated.
pub fn parse_schedule_times_list(raw: &str) -> Result<Vec<(u8, u8, u8)>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter at least one time in HH:MM:SS format.".to_string());
    }
    let mut times = Vec::new();
    for part in trimmed.split(',') {
        let s = part.trim();
        if s.is_empty() {
            continue;
        }
        let segs: Vec<&str> = s.split(':').collect();
        if segs.len() != 3 {
            return Err(format!(
                "Invalid time '{s}'; use HH:MM:SS (e.g. 09:00:00, 12:30:00)."
            ));
        }
        let h: u8 = segs[0]
            .parse()
            .map_err(|_| format!("Invalid hour in '{s}'."))?;
        let m: u8 = segs[1]
            .parse()
            .map_err(|_| format!("Invalid minute in '{s}'."))?;
        let sec: u8 = segs[2]
            .parse()
            .map_err(|_| format!("Invalid second in '{s}'."))?;
        if h > 23 || m > 59 || sec > 59 {
            return Err(format!("Time '{s}' out of range (00:00:00..=23:59:59)."));
        }
        times.push((h, m, sec));
    }
    if times.is_empty() {
        return Err("Enter at least one time in HH:MM:SS format.".to_string());
    }
    times.sort_unstable();
    times.dedup();
    Ok(times)
}

/// Proleptic Gregorian local date-time (naive, no timezone offset stored).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalDateTime {
    /// Constructs a validated [`LocalDateTime`].
    pub fn new(
        year: i32,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Result<Self, SchedulePlanError> {
        let dt = Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        if dt.is_valid() {
            Ok(dt)
        } else {
            Err(SchedulePlanError::InvalidDateTime)
        }
    }

    /// Returns `true` if `year` is a Gregorian leap year.
    pub const fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    /// Number of days in `month` (1..=12) for `year`, or `0` if `month` is out of range.
    pub const fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 0,
        }
    }

    pub const fn is_valid(&self) -> bool {
        let dim = Self::days_in_month(self.year, self.month);
        dim > 0
            && self.day >= 1
            && self.day <= dim
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
    }

    /// Returns the day of the week using Howard Hinnant's civil-from-days formula.
    pub fn weekday(&self) -> Weekday {
        let days = days_from_civil(self.year, self.month, self.day);
        match (days + 3).rem_euclid(7) {
            0 => Weekday::Mon,
            1 => Weekday::Tue,
            2 => Weekday::Wed,
            3 => Weekday::Thu,
            4 => Weekday::Fri,
            5 => Weekday::Sat,
            _ => Weekday::Sun,
        }
    }

    /// Returns a new [`LocalDateTime`] shifted by `days` calendar days, preserving time.
    pub fn add_days(&self, days: i32) -> Option<Self> {
        let base = days_from_civil(self.year, self.month, self.day);
        let shifted = base.checked_add(i64::from(days))?;
        let (year, month, day) = civil_from_days(shifted)?;
        Some(Self {
            year,
            month,
            day,
            hour: self.hour,
            minute: self.minute,
            second: self.second,
        })
    }

    /// Naive linear seconds since `1970-01-01 00:00:00` (no DST/timezone adjustment).
    /// Useful for comparing durations and detecting forward/backward clock jumps.
    pub fn to_epoch_secs_naive(&self) -> Option<i64> {
        if !self.is_valid() {
            return None;
        }
        let days = days_from_civil(self.year, self.month, self.day);
        let day_secs = days.checked_mul(86_400)?;
        let time_secs =
            i64::from(self.hour) * 3_600 + i64::from(self.minute) * 60 + i64::from(self.second);
        day_secs.checked_add(time_secs)
    }

    fn with_time(&self, hour: u8, minute: u8, second: u8) -> Self {
        Self {
            year: self.year,
            month: self.month,
            day: self.day,
            hour,
            minute,
            second,
        }
    }
}

/// Howard Hinnant's `days_from_civil`: returns days since `1970-01-01`.
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> Option<(i32, u8, u8)> {
    let z = z.checked_add(719_468)?;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = mp + if mp < 10 { 3 } else { -9 }; // [1, 12]
    let year = i32::try_from(y + if m <= 2 { 1 } else { 0 }).ok()?;
    Some((year, m as u8, d as u8))
}

/// Recurrence rule for scheduled execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduleRecurrence {
    Once {
        at: LocalDateTime,
    },
    Daily {
        hour: u8,
        minute: u8,
        second: u8,
    },
    Weekdays {
        hour: u8,
        minute: u8,
        second: u8,
    },
    /// Runs on selected days of the week (`bit 0 = Mon` .. `bit 6 = Sun`).
    CustomDays {
        hour: u8,
        minute: u8,
        second: u8,
        weekday_mask: u8,
    },
}

/// A scheduled automation plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SchedulePlan {
    pub recurrence: ScheduleRecurrence,
    pub enabled: bool,
    /// Optional additional daily times (`(hour, minute, second)`) evaluated alongside the
    /// primary time for `Daily`, `Weekdays`, and `CustomDays` recurrences.
    pub extra_times: Vec<(u8, u8, u8)>,
}

impl SchedulePlan {
    /// Returns all sorted, deduplicated `(hour, minute, second)` times for a recurring plan.
    fn all_times(&self, primary: (u8, u8, u8)) -> Vec<(u8, u8, u8)> {
        let mut times = Vec::with_capacity(1 + self.extra_times.len());
        times.push(primary);
        for &(h, m, s) in &self.extra_times {
            if h <= 23 && m <= 59 && s <= 59 {
                times.push((h, m, s));
            }
        }
        times.sort_unstable();
        times.dedup();
        times
    }
}

/// Errors returned when validating a [`SchedulePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulePlanError {
    InvalidDateTime,
    Disabled,
}

impl fmt::Display for SchedulePlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchedulePlanError::InvalidDateTime => f.write_str("Invalid date or time in schedule."),
            SchedulePlanError::Disabled => f.write_str("Schedule is disabled."),
        }
    }
}

impl std::error::Error for SchedulePlanError {}

/// Outcome of [`evaluate_tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleEvaluation {
    /// `true` only when the latest due occurrence falls within `grace_secs` of `now`.
    pub due_now: bool,
    /// Next strictly future occurrence after `now`.
    pub next_run: Option<LocalDateTime>,
    /// Number of obsolete missed occurrences skipped to prevent backlog bursts.
    pub skipped_missed: u64,
}

/// Computes the next scheduled occurrence strictly after `now`.
pub fn next_run_after(plan: &SchedulePlan, now: &LocalDateTime) -> Option<LocalDateTime> {
    if !plan.enabled || !now.is_valid() {
        return None;
    }

    match plan.recurrence {
        ScheduleRecurrence::Once { at } => {
            if at.is_valid() && at > *now {
                Some(at)
            } else {
                None
            }
        }
        ScheduleRecurrence::Daily {
            hour,
            minute,
            second,
        } => {
            let times = plan.all_times((hour, minute, second));
            for day_offset in 0..=1 {
                let base = now.add_days(day_offset)?;
                for &(h, m, s) in &times {
                    let cand = base.with_time(h, m, s);
                    if cand.is_valid() && cand > *now {
                        return Some(cand);
                    }
                }
            }
            None
        }
        ScheduleRecurrence::Weekdays {
            hour,
            minute,
            second,
        } => {
            let times = plan.all_times((hour, minute, second));
            for day_offset in 0..=7 {
                let base = now.add_days(day_offset)?;
                if !base.weekday().is_weekday() {
                    continue;
                }
                for &(h, m, s) in &times {
                    let cand = base.with_time(h, m, s);
                    if cand.is_valid() && cand > *now {
                        return Some(cand);
                    }
                }
            }
            None
        }
        ScheduleRecurrence::CustomDays {
            hour,
            minute,
            second,
            weekday_mask,
        } => {
            if weekday_mask == 0 || (weekday_mask & !0x7F) != 0 {
                return None;
            }
            let times = plan.all_times((hour, minute, second));
            for day_offset in 0..=7 {
                let base = now.add_days(day_offset)?;
                if (weekday_mask & base.weekday().bit()) == 0 {
                    continue;
                }
                for &(h, m, s) in &times {
                    let cand = base.with_time(h, m, s);
                    if cand.is_valid() && cand > *now {
                        return Some(cand);
                    }
                }
            }
            None
        }
    }
}

/// Evaluates whether a scheduled plan is due at `now` given `last_check` and `grace_secs`.
///
/// Guarantees:
/// - Never bursts missed runs after sleep or forward DST jumps.
/// - Never panics or double-fires on backward clock jumps (DST fall-back / NTP).
pub fn evaluate_tick(
    plan: &SchedulePlan,
    last_check: Option<&LocalDateTime>,
    now: &LocalDateTime,
    grace_secs: u64,
) -> ScheduleEvaluation {
    let next_run = next_run_after(plan, now);
    if !plan.enabled || !now.is_valid() {
        return ScheduleEvaluation {
            due_now: false,
            next_run: None,
            skipped_missed: 0,
        };
    }

    let Some(prev) = last_check else {
        return ScheduleEvaluation {
            due_now: false,
            next_run,
            skipped_missed: 0,
        };
    };

    if !prev.is_valid() || now <= prev {
        // Backward clock jump or invalid prior timestamp: stay safe, never double-fire.
        return ScheduleEvaluation {
            due_now: false,
            next_run,
            skipped_missed: 0,
        };
    }

    // Collect occurrences in `(prev, now]` cleanly without risking unbounded loops.
    let Some(first_due) = next_run_after(plan, prev).filter(|dt| dt <= now) else {
        return ScheduleEvaluation {
            due_now: false,
            next_run,
            skipped_missed: 0,
        };
    };

    let (count, latest_due) = match plan.recurrence {
        ScheduleRecurrence::Once { .. } => (1u64, first_due),
        ScheduleRecurrence::Daily { .. } if plan.extra_times.is_empty() => {
            let first_day = days_from_civil(first_due.year, first_due.month, first_due.day);
            let now_day = days_from_civil(now.year, now.month, now.day);
            let mut latest_day = now_day;
            let today_target = now.with_time(first_due.hour, first_due.minute, first_due.second);
            if today_target > *now {
                latest_day -= 1;
            }
            let count = (latest_day - first_day + 1).max(1) as u64;
            let latest = first_due
                .add_days((latest_day - first_day).clamp(0, i64::from(i32::MAX)) as i32)
                .unwrap_or(first_due);
            (count, latest)
        }
        ScheduleRecurrence::Daily { .. }
        | ScheduleRecurrence::Weekdays { .. }
        | ScheduleRecurrence::CustomDays { .. } => {
            let mut count = 1u64;
            let mut latest = first_due;
            const MAX_SCAN: u64 = 10_000;
            while count < MAX_SCAN {
                let Some(next) = next_run_after(plan, &latest).filter(|dt| dt <= now) else {
                    break;
                };
                latest = next;
                count += 1;
            }
            (count, latest)
        }
    };

    let delta_secs = now
        .to_epoch_secs_naive()
        .zip(latest_due.to_epoch_secs_naive())
        .map(|(n, l)| n.saturating_sub(l));

    let within_grace = delta_secs.is_some_and(|d| d >= 0 && d as u64 <= grace_secs);
    if within_grace {
        ScheduleEvaluation {
            due_now: true,
            next_run,
            skipped_missed: count.saturating_sub(1),
        }
    } else {
        ScheduleEvaluation {
            due_now: false,
            next_run,
            skipped_missed: count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, m: u8, d: u8, h: u8, min: u8, s: u8) -> LocalDateTime {
        LocalDateTime::new(y, m, d, h, min, s).unwrap()
    }

    #[test]
    fn leap_year_validation_and_weekdays() {
        assert!(LocalDateTime::is_leap_year(2024));
        assert!(!LocalDateTime::is_leap_year(2023));
        assert!(LocalDateTime::is_leap_year(2000));
        assert!(!LocalDateTime::is_leap_year(1900));

        assert!(LocalDateTime::new(2024, 2, 29, 12, 0, 0).is_ok());
        assert!(LocalDateTime::new(2023, 2, 29, 12, 0, 0).is_err());
        assert!(LocalDateTime::new(2024, 13, 1, 0, 0, 0).is_err());
        assert!(LocalDateTime::new(2024, 1, 1, 24, 0, 0).is_err());

        assert_eq!(dt(1970, 1, 1, 0, 0, 0).weekday(), Weekday::Thu);
        assert_eq!(dt(2024, 2, 29, 0, 0, 0).weekday(), Weekday::Thu);
        assert_eq!(dt(2026, 12, 25, 0, 0, 0).weekday(), Weekday::Fri);
    }

    #[test]
    fn once_daily_and_weekdays_next_run() {
        let now = dt(2026, 12, 25, 10, 0, 0); // Friday

        let once_future = SchedulePlan {
            recurrence: ScheduleRecurrence::Once {
                at: dt(2026, 12, 25, 12, 0, 0),
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(
            next_run_after(&once_future, &now),
            Some(dt(2026, 12, 25, 12, 0, 0))
        );

        let once_past = SchedulePlan {
            recurrence: ScheduleRecurrence::Once {
                at: dt(2026, 12, 25, 9, 0, 0),
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(next_run_after(&once_past, &now), None);

        let daily = SchedulePlan {
            recurrence: ScheduleRecurrence::Daily {
                hour: 9,
                minute: 30,
                second: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(
            next_run_after(&daily, &now),
            Some(dt(2026, 12, 26, 9, 30, 0))
        );
        assert_eq!(
            next_run_after(&daily, &dt(2026, 12, 25, 8, 0, 0)),
            Some(dt(2026, 12, 25, 9, 30, 0))
        );

        // Friday after 09:30 -> skips Sat/Sun, lands on Monday 2026-12-28.
        let weekdays = SchedulePlan {
            recurrence: ScheduleRecurrence::Weekdays {
                hour: 9,
                minute: 30,
                second: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(
            next_run_after(&weekdays, &now),
            Some(dt(2026, 12, 28, 9, 30, 0))
        );
        // Saturday -> Monday 2026-12-28.
        assert_eq!(
            next_run_after(&weekdays, &dt(2026, 12, 26, 8, 0, 0)),
            Some(dt(2026, 12, 28, 9, 30, 0))
        );
    }

    #[test]
    fn forward_sleep_jump_skips_missed_and_grace_window_fires_once() {
        let daily = SchedulePlan {
            recurrence: ScheduleRecurrence::Daily {
                hour: 9,
                minute: 0,
                second: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };

        // Exact hit within 60 s grace window.
        let ev = evaluate_tick(
            &daily,
            Some(&dt(2026, 12, 25, 8, 59, 0)),
            &dt(2026, 12, 25, 9, 0, 20),
            60,
        );
        assert!(ev.due_now);
        assert_eq!(ev.skipped_missed, 0);
        assert_eq!(ev.next_run, Some(dt(2026, 12, 26, 9, 0, 0)));

        // Sleep across 3 days, waking 1 hour after the 3rd occurrence (outside grace).
        let ev_missed = evaluate_tick(
            &daily,
            Some(&dt(2026, 12, 25, 8, 0, 0)),
            &dt(2026, 12, 27, 10, 0, 0),
            60,
        );
        assert!(!ev_missed.due_now);
        assert_eq!(ev_missed.skipped_missed, 3);
        assert_eq!(ev_missed.next_run, Some(dt(2026, 12, 28, 9, 0, 0)));
    }

    #[test]
    fn backward_clock_jump_is_safe_and_never_double_fires() {
        let daily = SchedulePlan {
            recurrence: ScheduleRecurrence::Daily {
                hour: 2,
                minute: 30,
                second: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        let ev = evaluate_tick(
            &daily,
            Some(&dt(2026, 11, 1, 2, 45, 0)),
            &dt(2026, 11, 1, 1, 45, 0),
            60,
        );
        assert!(!ev.due_now);
        assert_eq!(ev.skipped_missed, 0);
        assert_eq!(ev.next_run, Some(dt(2026, 11, 1, 2, 30, 0)));
    }

    #[test]
    fn custom_days_bitmask_skips_unselected_and_rejects_empty() {
        let mwf = Weekday::Mon.bit() | Weekday::Wed.bit() | Weekday::Fri.bit();
        let plan = SchedulePlan {
            recurrence: ScheduleRecurrence::CustomDays {
                hour: 9,
                minute: 0,
                second: 0,
                weekday_mask: mwf,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(dt(2026, 6, 15, 10, 0, 0).weekday(), Weekday::Mon);
        assert_eq!(
            next_run_after(&plan, &dt(2026, 6, 15, 10, 0, 0)),
            Some(dt(2026, 6, 17, 9, 0, 0))
        );
        assert_eq!(
            next_run_after(&plan, &dt(2026, 6, 19, 10, 0, 0)),
            Some(dt(2026, 6, 22, 9, 0, 0))
        );
        let empty = SchedulePlan {
            recurrence: ScheduleRecurrence::CustomDays {
                hour: 9,
                minute: 0,
                second: 0,
                weekday_mask: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(next_run_after(&empty, &dt(2026, 6, 15, 8, 0, 0)), None);
        let invalid = SchedulePlan {
            recurrence: ScheduleRecurrence::CustomDays {
                hour: 9,
                minute: 0,
                second: 0,
                weekday_mask: 0x80,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        assert_eq!(next_run_after(&invalid, &dt(2026, 6, 15, 8, 0, 0)), None);
    }

    #[test]
    fn multiple_daily_times_picks_earliest_upcoming() {
        let plan = SchedulePlan {
            recurrence: ScheduleRecurrence::Daily {
                hour: 9,
                minute: 0,
                second: 0,
            },
            enabled: true,
            extra_times: vec![(17, 0, 0), (12, 30, 0)],
        };
        assert_eq!(
            next_run_after(&plan, &dt(2026, 6, 15, 10, 0, 0)),
            Some(dt(2026, 6, 15, 12, 30, 0))
        );
        assert_eq!(
            next_run_after(&plan, &dt(2026, 6, 15, 13, 0, 0)),
            Some(dt(2026, 6, 15, 17, 0, 0))
        );
        assert_eq!(
            next_run_after(&plan, &dt(2026, 6, 15, 18, 0, 0)),
            Some(dt(2026, 6, 16, 9, 0, 0))
        );
    }

    #[test]
    fn parse_weekday_mask_and_times_list() {
        let mwf = Weekday::Mon.bit() | Weekday::Wed.bit() | Weekday::Fri.bit();
        assert_eq!(parse_weekday_mask("Mon,Wed,Fri").unwrap(), mwf);
        assert_eq!(parse_weekday_mask("MWF").unwrap(), mwf);
        assert_eq!(parse_weekday_mask("1,3,5").unwrap(), mwf);
        assert_eq!(format_weekday_mask(mwf), "Mon,Wed,Fri");
        assert!(parse_weekday_mask("").is_err());
        assert!(parse_weekday_mask("Funday").is_err());

        assert_eq!(
            parse_schedule_times_list("17:00:00, 09:00:00, 12:30:00, 09:00:00").unwrap(),
            vec![(9, 0, 0), (12, 30, 0), (17, 0, 0)]
        );
        assert!(parse_schedule_times_list("").is_err());
        assert!(parse_schedule_times_list("25:00:00").is_err());
    }
}
