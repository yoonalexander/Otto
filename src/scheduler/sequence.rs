#![forbid(unsafe_code)]
//! Pure, deterministic, interruptible sequence mode scheduler.
//!
//! [`SequenceRunner`] is a zero-sleep cursor state machine designed to plug directly into
//! `Control::wait_until` for `delay_before` and `hold` durations.

use std::fmt;
use std::time::Duration;

use crate::input::keyboard::MAX_HOLD;

/// Repeat policy for a [`SequencePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SequenceRepeat {
    /// Run the sequence a single time.
    Once,
    /// Run the sequence exactly `n` times (`n >= 1`).
    Count(u64),
    /// Repeat until cancelled or shut down.
    Infinite,
}

/// One step in a [`SequencePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SequenceStep {
    pub action_index: usize,
    /// Interruptible delay before executing this step (`Duration::ZERO` allowed).
    pub delay_before: Duration,
    /// Interruptible hold duration for this step (bounded by [`MAX_HOLD`]).
    pub hold: Duration,
}

/// Validation errors for [`SequencePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceError {
    /// A sequence must contain at least one step.
    EmptySequence,
    /// `SequenceRepeat::Count(0)` is invalid.
    InvalidRepeatCount,
    /// A step's hold duration exceeds [`MAX_HOLD`].
    HoldTooLong {
        step_index: usize,
        requested: Duration,
        max: Duration,
    },
}

impl fmt::Display for SequenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SequenceError::EmptySequence => {
                f.write_str("A sequence must contain at least one step.")
            }
            SequenceError::InvalidRepeatCount => f.write_str("Repeat count must be at least 1."),
            SequenceError::HoldTooLong {
                step_index,
                requested,
                max,
            } => write!(
                f,
                "Step {} hold time {requested:?} exceeds the maximum of {max:?}.",
                step_index + 1
            ),
        }
    }
}

impl std::error::Error for SequenceError {}

/// Validated sequence plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequencePlan {
    steps: Vec<SequenceStep>,
    repeat: SequenceRepeat,
}

impl SequencePlan {
    pub fn new(steps: Vec<SequenceStep>, repeat: SequenceRepeat) -> Result<Self, SequenceError> {
        if steps.is_empty() {
            return Err(SequenceError::EmptySequence);
        }
        if matches!(repeat, SequenceRepeat::Count(0)) {
            return Err(SequenceError::InvalidRepeatCount);
        }
        for (step_index, step) in steps.iter().enumerate() {
            if step.hold > MAX_HOLD {
                return Err(SequenceError::HoldTooLong {
                    step_index,
                    requested: step.hold,
                    max: MAX_HOLD,
                });
            }
        }
        Ok(Self { steps, repeat })
    }

    pub fn steps(&self) -> &[SequenceStep] {
        &self.steps
    }

    pub const fn repeat(&self) -> SequenceRepeat {
        self.repeat
    }
}

/// One step yielded by [`SequenceRunner::next_step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SequenceCursor {
    /// Zero-based cycle number (saturates at `u64::MAX` for infinite runs).
    pub cycle: u64,
    pub step_index: usize,
    pub action_index: usize,
    pub delay_before: Duration,
    pub hold: Duration,
}

/// Deterministic, non-sleeping cursor over a [`SequencePlan`].
#[derive(Debug, Clone)]
pub struct SequenceRunner {
    plan: SequencePlan,
    cycle: u64,
    step_index: usize,
    completed_cycles: u64,
    finished: bool,
}

impl SequenceRunner {
    pub fn new(plan: SequencePlan) -> Self {
        Self {
            plan,
            cycle: 0,
            step_index: 0,
            completed_cycles: 0,
            finished: false,
        }
    }

    pub const fn completed_cycles(&self) -> u64 {
        self.completed_cycles
    }

    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Resets the runner back to cycle 0, step 0.
    pub fn reset(&mut self) {
        self.cycle = 0;
        self.step_index = 0;
        self.completed_cycles = 0;
        self.finished = false;
    }

    /// Advances to and returns the next step to execute, or `None` when finished.
    pub fn next_step(&mut self) -> Option<SequenceCursor> {
        if self.finished {
            return None;
        }

        let step = self.plan.steps[self.step_index];
        let cursor = SequenceCursor {
            cycle: self.cycle,
            step_index: self.step_index,
            action_index: step.action_index,
            delay_before: step.delay_before,
            hold: step.hold,
        };

        self.step_index += 1;
        if self.step_index >= self.plan.steps.len() {
            self.step_index = 0;
            self.completed_cycles = self.completed_cycles.saturating_add(1);
            match self.plan.repeat {
                SequenceRepeat::Once => self.finished = true,
                SequenceRepeat::Count(limit) => {
                    if self.completed_cycles >= limit {
                        self.finished = true;
                    } else {
                        self.cycle = self.cycle.saturating_add(1);
                    }
                }
                SequenceRepeat::Infinite => {
                    self.cycle = self.cycle.saturating_add(1);
                }
            }
        }

        Some(cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::clock::{Clock, FakeClock};
    use std::time::Instant;

    fn step(action_index: usize, delay_ms: u64, hold_ms: u64) -> SequenceStep {
        SequenceStep {
            action_index,
            delay_before: Duration::from_millis(delay_ms),
            hold: Duration::from_millis(hold_ms),
        }
    }

    #[test]
    fn once_executes_all_steps_in_order_then_stops() {
        let plan = SequencePlan::new(
            vec![step(0, 10, 20), step(1, 30, 0), step(2, 0, 50)],
            SequenceRepeat::Once,
        )
        .unwrap();
        let mut runner = SequenceRunner::new(plan);

        let mut visited = Vec::new();
        while let Some(c) = runner.next_step() {
            visited.push((c.cycle, c.step_index, c.action_index));
        }

        assert_eq!(visited, vec![(0, 0, 0), (0, 1, 1), (0, 2, 2)]);
        assert!(runner.is_finished());
        assert_eq!(runner.completed_cycles(), 1);
        assert_eq!(runner.next_step(), None);
    }

    #[test]
    fn count_three_executes_exact_three_cycles() {
        let plan = SequencePlan::new(
            vec![step(10, 5, 5), step(20, 10, 0)],
            SequenceRepeat::Count(3),
        )
        .unwrap();
        let mut runner = SequenceRunner::new(plan);

        let mut visited = Vec::new();
        while let Some(c) = runner.next_step() {
            visited.push((c.cycle, c.action_index));
        }

        assert_eq!(
            visited,
            vec![(0, 10), (0, 20), (1, 10), (1, 20), (2, 10), (2, 20)]
        );
        assert!(runner.is_finished());
        assert_eq!(runner.completed_cycles(), 3);
    }

    #[test]
    fn infinite_repeats_across_multiple_cycles_and_resets_cleanly() {
        let plan = SequencePlan::new(vec![step(0, 0, 0), step(1, 0, 0)], SequenceRepeat::Infinite)
            .unwrap();
        let mut runner = SequenceRunner::new(plan);

        for expected_cycle in 0..5 {
            let a = runner.next_step().unwrap();
            let b = runner.next_step().unwrap();
            assert_eq!((a.cycle, a.action_index), (expected_cycle, 0));
            assert_eq!((b.cycle, b.action_index), (expected_cycle, 1));
        }
        assert!(!runner.is_finished());
        assert_eq!(runner.completed_cycles(), 5);

        runner.reset();
        assert_eq!(runner.completed_cycles(), 0);
        assert!(!runner.is_finished());
        let first = runner.next_step().unwrap();
        assert_eq!((first.cycle, first.step_index), (0, 0));
    }

    #[test]
    fn validation_rejects_empty_zero_count_and_excessive_hold() {
        assert_eq!(
            SequencePlan::new(vec![], SequenceRepeat::Once).unwrap_err(),
            SequenceError::EmptySequence
        );
        assert_eq!(
            SequencePlan::new(vec![step(0, 0, 0)], SequenceRepeat::Count(0)).unwrap_err(),
            SequenceError::InvalidRepeatCount
        );
        let over = MAX_HOLD + Duration::from_nanos(1);
        assert_eq!(
            SequencePlan::new(
                vec![SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold: over,
                }],
                SequenceRepeat::Once,
            )
            .unwrap_err(),
            SequenceError::HoldTooLong {
                step_index: 0,
                requested: over,
                max: MAX_HOLD,
            }
        );
    }

    #[test]
    fn fake_clock_tracks_deterministic_step_deadlines() {
        let t0 = Instant::now();
        let mut clock = FakeClock::new(t0);
        let plan = SequencePlan::new(
            vec![step(0, 100, 50), step(1, 200, 25)],
            SequenceRepeat::Once,
        )
        .unwrap();
        let mut runner = SequenceRunner::new(plan);

        let mut total = Duration::ZERO;
        while let Some(c) = runner.next_step() {
            assert!(clock.advance(c.delay_before));
            assert!(clock.advance(c.hold));
            total += c.delay_before + c.hold;
        }

        assert_eq!(total, Duration::from_millis(375));
        assert_eq!(clock.now().duration_since(t0), Duration::from_millis(375));
    }
}
