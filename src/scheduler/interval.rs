#![forbid(unsafe_code)]
//! Drift-free interval deadline grid with deterministic ordering and missed-tick skipping.
//!
//! Deadlines follow the fixed grid `D_n = start + n * interval` (`n >= 1`), never relative
//! to when the previous execution finished. If one or more ticks were missed, [`pop_due`]
//! emits at most one occurrence per action aligned to the latest due grid tick and reports
//! how many obsolete intermediate ticks were skipped.

use std::fmt;
use std::time::{Duration, Instant};

/// Scheduling specification for a single repeating action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntervalSpec {
    pub action_index: usize,
    pub interval: Duration,
}

impl IntervalSpec {
    /// Validates and constructs an interval specification.
    ///
    /// Rejects `Duration::ZERO` with [`ScheduleError::InvalidInterval`].
    pub fn new(action_index: usize, interval: Duration) -> Result<Self, ScheduleError> {
        if interval.is_zero() {
            return Err(ScheduleError::InvalidInterval { action_index });
        }
        Ok(Self {
            action_index,
            interval,
        })
    }
}

/// Errors returned while constructing or validating a schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleError {
    /// Interval must be strictly greater than zero.
    InvalidInterval { action_index: usize },
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScheduleError::InvalidInterval { action_index } => write!(
                f,
                "Action {action_index} has an invalid zero interval; interval must be greater than zero."
            ),
        }
    }
}

impl std::error::Error for ScheduleError {}

/// A single action occurrence returned by [`IntervalScheduler::pop_due`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueEvent {
    pub action_index: usize,
    pub deadline: Instant,
    pub tick_index: u64,
    /// Number of obsolete earlier ticks skipped to prevent a catch-up burst.
    pub skipped_ticks: u64,
}

#[derive(Debug, Clone, Copy)]
struct EntryState {
    action_index: usize,
    interval: Duration,
    next_tick: u64,
    next_deadline: Instant,
    active: bool,
}

/// Fixed-grid interval scheduler supporting multiple independent actions.
#[derive(Debug, Clone)]
pub struct IntervalScheduler {
    start: Instant,
    entries: Vec<EntryState>,
}

impl IntervalScheduler {
    /// Builds a scheduler anchored at `start`.
    ///
    /// First deadline for each action is `start + interval` (`tick_index = 1`).
    /// If an initial deadline cannot be represented (overflow), that entry is created
    /// inactive rather than panicking.
    pub fn new(start: Instant, specs: &[IntervalSpec]) -> Result<Self, ScheduleError> {
        let mut entries = Vec::with_capacity(specs.len());
        for &spec in specs {
            if spec.interval.is_zero() {
                return Err(ScheduleError::InvalidInterval {
                    action_index: spec.action_index,
                });
            }
            match deadline_for_tick(start, spec.interval, 1) {
                Some(first_deadline) => entries.push(EntryState {
                    action_index: spec.action_index,
                    interval: spec.interval,
                    next_tick: 1,
                    next_deadline: first_deadline,
                    active: true,
                }),
                None => entries.push(EntryState {
                    action_index: spec.action_index,
                    interval: spec.interval,
                    next_tick: 1,
                    next_deadline: start,
                    active: false,
                }),
            }
        }
        Ok(Self { start, entries })
    }

    /// Anchor timestamp `T_0` for all deadline grids.
    pub const fn start(&self) -> Instant {
        self.start
    }

    /// Number of active entries remaining in the scheduler.
    pub fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.active).count()
    }

    /// Earliest upcoming deadline across all active entries, or `None` if empty/exhausted.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries
            .iter()
            .filter(|e| e.active)
            .map(|e| e.next_deadline)
            .min()
    }

    /// Collects all actions due at or before `now` in `(deadline, action_index)` order.
    ///
    /// For any action that missed multiple ticks, emits exactly one occurrence aligned to
    /// the latest due grid tick and records the count of skipped intermediate ticks.
    pub fn pop_due(&mut self, now: Instant) -> Vec<DueEvent> {
        let mut due = Vec::new();
        let elapsed_nanos = now.saturating_duration_since(self.start).as_nanos();

        for entry in &mut self.entries {
            if !entry.active || entry.next_deadline > now {
                continue;
            }

            let interval_nanos = entry.interval.as_nanos();
            let raw_tick = elapsed_nanos / interval_nanos;
            let latest_tick = raw_tick.min(u128::from(u64::MAX)) as u64;
            let emit_tick = latest_tick.max(entry.next_tick);
            let skipped_ticks = emit_tick.saturating_sub(entry.next_tick);

            let deadline = deadline_for_tick(self.start, entry.interval, emit_tick)
                .unwrap_or(entry.next_deadline);
            due.push(DueEvent {
                action_index: entry.action_index,
                deadline,
                tick_index: emit_tick,
                skipped_ticks,
            });

            if let Some(next_tick) = emit_tick.checked_add(1)
                && let Some(next_deadline) =
                    deadline_for_tick(self.start, entry.interval, next_tick)
            {
                entry.next_tick = next_tick;
                entry.next_deadline = next_deadline;
            } else {
                // Reached Instant / u64 representation limit: deactivate cleanly.
                entry.active = false;
            }
        }

        due.sort_by_key(|e| (e.deadline, e.action_index));
        due
    }
}

fn deadline_for_tick(start: Instant, interval: Duration, tick_index: u64) -> Option<Instant> {
    let total_nanos = interval.as_nanos().checked_mul(u128::from(tick_index))?;
    let secs = u64::try_from(total_nanos / 1_000_000_000).ok()?;
    let nanos = (total_nanos % 1_000_000_000) as u32;
    start.checked_add(Duration::new(secs, nanos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::clock::{Clock, FakeClock};

    #[test]
    fn simulated_24_hour_zero_drift() {
        let start = Instant::now();
        let mut clock = FakeClock::new(start);
        let interval = Duration::from_secs(1);
        let spec = IntervalSpec::new(0, interval).unwrap();
        let mut sched = IntervalScheduler::new(start, &[spec]).unwrap();

        let ticks: u64 = 24 * 60 * 60; // 86,400 ticks
        for expected_tick in 1..=ticks {
            let expected_deadline = start + Duration::from_secs(expected_tick);
            assert_eq!(sched.next_deadline(), Some(expected_deadline));

            // Advance to exact deadline plus variable simulated execution overhead (1..=40 ms).
            let overhead = Duration::from_millis((expected_tick % 40) + 1);
            let target = expected_deadline + overhead;
            let delta = target.duration_since(clock.now());
            assert!(clock.advance(delta));

            let due = sched.pop_due(clock.now());
            assert_eq!(due.len(), 1);
            assert_eq!(due[0].action_index, 0);
            assert_eq!(due[0].tick_index, expected_tick);
            assert_eq!(due[0].deadline, expected_deadline);
            assert_eq!(due[0].skipped_ticks, 0);
        }

        // After 24 full hours with overhead on every tick, the next deadline has 0 ms drift.
        assert_eq!(
            sched.next_deadline(),
            Some(start + Duration::from_secs(ticks + 1))
        );
    }

    #[test]
    fn deterministic_tie_breaking_by_deadline_then_action_index() {
        let start = Instant::now();
        let specs = [
            IntervalSpec::new(3, Duration::from_millis(500)).unwrap(),
            IntervalSpec::new(1, Duration::from_millis(500)).unwrap(),
            IntervalSpec::new(2, Duration::from_millis(250)).unwrap(),
        ];
        let mut sched = IntervalScheduler::new(start, &specs).unwrap();

        // At 500 ms, action 2 is on tick 2 (deadline 500 ms) and actions 1 & 3 are on tick 1
        // (deadline 500 ms). Order must be (deadline, action_index): 1, 2, 3.
        let due = sched.pop_due(start + Duration::from_millis(500));
        let indices: Vec<usize> = due.iter().map(|e| e.action_index).collect();
        assert_eq!(indices, vec![1, 2, 3]);
        assert_eq!(due[0].skipped_ticks, 0);
        assert_eq!(due[1].skipped_ticks, 1); // tick 1 (250 ms) was skipped
        assert_eq!(due[2].skipped_ticks, 0);
    }

    #[test]
    fn missed_tick_skipping_after_one_hour_jump() {
        let start = Instant::now();
        let spec = IntervalSpec::new(0, Duration::from_secs(1)).unwrap();
        let mut sched = IntervalScheduler::new(start, &[spec]).unwrap();

        let due = sched.pop_due(start + Duration::from_secs(3600));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].tick_index, 3600);
        assert_eq!(due[0].deadline, start + Duration::from_secs(3600));
        assert_eq!(due[0].skipped_ticks, 3599);
        assert_eq!(
            sched.next_deadline(),
            Some(start + Duration::from_secs(3601))
        );
    }

    #[test]
    fn zero_interval_rejected_and_empty_scheduler_is_safe() {
        assert_eq!(
            IntervalSpec::new(2, Duration::ZERO).unwrap_err(),
            ScheduleError::InvalidInterval { action_index: 2 }
        );
        let start = Instant::now();
        assert!(
            IntervalScheduler::new(
                start,
                &[IntervalSpec {
                    action_index: 0,
                    interval: Duration::ZERO,
                }],
            )
            .is_err()
        );

        let mut empty = IntervalScheduler::new(start, &[]).unwrap();
        assert_eq!(empty.active_count(), 0);
        assert_eq!(empty.next_deadline(), None);
        assert!(empty.pop_due(start + Duration::from_secs(10)).is_empty());
    }

    #[test]
    fn huge_interval_overflow_deactivates_cleanly_without_panic() {
        let start = Instant::now();
        let spec = IntervalSpec::new(0, Duration::MAX).unwrap();
        let sched = IntervalScheduler::new(start, &[spec]).unwrap();
        assert_eq!(sched.active_count(), 0);
        assert_eq!(sched.next_deadline(), None);
    }
}
