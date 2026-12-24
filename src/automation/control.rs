#![forbid(unsafe_code)]
//! Authoritative lifecycle control, cancellation, generation fencing, and dispatch gate.
//!
//! Implements the synchronization contract in `docs/ARCHITECTURE.md` §4:
//! - `ControlState` behind a single `Mutex` + `Condvar` is the sole source of truth
//!   (no separate atomic generation field).
//! - Lock order is strictly `dispatch_gate` -> `state`. `request_cancel` never takes
//!   `dispatch_gate`, so cancellation requests stay O(1) and non-blocking even while
//!   a `SendInput` call is in flight.
//! - `wait_until` checks `classify` under the lock before sleeping, uses
//!   `wait_timeout_while` with `!should_interrupt`, and recomputes remaining time from
//!   the monotonic [`Clock`] on every wakeup.

use std::fmt;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

use crate::scheduler::clock::Clock;

/// Engine lifecycle phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    Idle,
    Running,
    Paused,
    Stopping,
    /// Unresolved fault (e.g. failed held-input cleanup or engine panic). Restart is
    /// forbidden until explicitly resolved back to `Idle`.
    Faulted,
}

/// Mutex-protected single source of truth for run coordination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlState {
    pub run_gen: u64,
    pub cancelled_gen: u64,
    pub paused: bool,
    pub shutdown: bool,
    pub acked_gen: u64,
    pub phase: Phase,
}

impl Default for ControlState {
    fn default() -> Self {
        Self {
            run_gen: 0,
            cancelled_gen: 0,
            paused: false,
            shutdown: false,
            acked_gen: 0,
            phase: Phase::Idle,
        }
    }
}

/// Why [`Control::wait_until`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    Deadline,
    Paused,
    Cancelled,
    Shutdown,
    Superseded,
}

/// Interrupt predicate: returns `true` when `wait_until` must stop waiting for `run_gen`.
pub const fn should_interrupt(s: &ControlState, run_gen: u64) -> bool {
    s.shutdown || s.paused || s.cancelled_gen >= run_gen || s.run_gen != run_gen
}

/// Classifies an interrupt condition with fixed priority:
/// `Shutdown` > `Cancelled` > `Superseded` > `Paused`.
pub const fn classify(s: &ControlState, run_gen: u64) -> Option<WaitOutcome> {
    if s.shutdown {
        Some(WaitOutcome::Shutdown)
    } else if s.cancelled_gen >= run_gen {
        Some(WaitOutcome::Cancelled)
    } else if s.run_gen != run_gen {
        Some(WaitOutcome::Superseded)
    } else if s.paused {
        Some(WaitOutcome::Paused)
    } else {
        None
    }
}

/// Errors returned by lifecycle control transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlError {
    NotIdle { phase: Phase },
    StaleGeneration { requested: u64, current: u64 },
    AlreadyCancelled { run_gen: u64 },
    ShutdownInProgress,
    InvalidPhase { phase: Phase },
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::NotIdle { phase } => {
                write!(f, "Cannot start a new run while engine phase is {phase:?}.")
            }
            ControlError::StaleGeneration { requested, current } => write!(
                f,
                "Command targets stale generation {requested} (current generation is {current})."
            ),
            ControlError::AlreadyCancelled { run_gen } => {
                write!(f, "Generation {run_gen} has already been cancelled.")
            }
            ControlError::ShutdownInProgress => {
                f.write_str("Cannot perform transition while shutdown is in progress.")
            }
            ControlError::InvalidPhase { phase } => {
                write!(f, "Operation is not valid while engine phase is {phase:?}.")
            }
        }
    }
}

impl std::error::Error for ControlError {}

/// Reason [`Control::try_dispatch_with_gate`] refused to invoke the dispatch closure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchRefused {
    Shutdown,
    Cancelled,
    Superseded,
    Paused,
    NotRunning { phase: Phase },
}

/// Shared coordination object between UI/hotkey threads and the engine thread.
pub struct Control {
    state: Mutex<ControlState>,
    cv: Condvar,
    /// Held exclusively by the engine across the check-and-dispatch decision and during
    /// `acknowledge_cancel`. Lock order: always `dispatch_gate` before `state`.
    dispatch_gate: Mutex<()>,
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Control {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(ControlState {
                run_gen: 0,
                cancelled_gen: 0,
                paused: false,
                shutdown: false,
                acked_gen: 0,
                phase: Phase::Idle,
            }),
            cv: Condvar::new(),
            dispatch_gate: Mutex::new(()),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, ControlState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns a copy of the current authoritative state.
    pub fn snapshot(&self) -> ControlState {
        *self.lock_state()
    }

    /// Non-blocking, idempotent cancellation request (`cancelled_gen = max(..., run_gen)`).
    /// Safe to call from any thread (UI, hotkey thread). Never acquires `dispatch_gate`.
    pub fn request_cancel(&self, run_gen: u64) {
        let mut s = self.lock_state();
        s.cancelled_gen = s.cancelled_gen.max(run_gen);
        self.cv.notify_all();
    }

    /// Signals shutdown and wakes all waiters. Non-blocking; never acquires `dispatch_gate`.
    pub fn request_shutdown(&self) {
        let mut s = self.lock_state();
        s.shutdown = true;
        self.cv.notify_all();
    }

    /// Starts a new run generation. Succeeds **only** when `phase == Phase::Idle` and
    /// shutdown has not been requested.
    pub fn begin_run(&self) -> Result<u64, ControlError> {
        let mut s = self.lock_state();
        if s.shutdown {
            return Err(ControlError::ShutdownInProgress);
        }
        if s.phase != Phase::Idle {
            return Err(ControlError::NotIdle { phase: s.phase });
        }
        s.run_gen = s.run_gen.saturating_add(1);
        s.paused = false;
        s.phase = Phase::Running;
        let run_gen = s.run_gen;
        self.cv.notify_all();
        Ok(run_gen)
    }

    /// Requests pausing `run_gen`. Rejects stale, cancelled, or non-running generations.
    pub fn request_pause(&self, run_gen: u64) -> Result<(), ControlError> {
        let mut s = self.lock_state();
        if s.shutdown {
            return Err(ControlError::ShutdownInProgress);
        }
        if s.run_gen != run_gen {
            return Err(ControlError::StaleGeneration {
                requested: run_gen,
                current: s.run_gen,
            });
        }
        if s.cancelled_gen >= run_gen {
            return Err(ControlError::AlreadyCancelled { run_gen });
        }
        if s.phase != Phase::Running {
            return Err(ControlError::InvalidPhase { phase: s.phase });
        }
        s.paused = true;
        s.phase = Phase::Paused;
        self.cv.notify_all();
        Ok(())
    }

    /// Requests resuming `run_gen`. Rejects stale, cancelled, or non-paused generations.
    pub fn request_resume(&self, run_gen: u64) -> Result<(), ControlError> {
        let mut s = self.lock_state();
        if s.shutdown {
            return Err(ControlError::ShutdownInProgress);
        }
        if s.run_gen != run_gen {
            return Err(ControlError::StaleGeneration {
                requested: run_gen,
                current: s.run_gen,
            });
        }
        if s.cancelled_gen >= run_gen {
            return Err(ControlError::AlreadyCancelled { run_gen });
        }
        if s.phase != Phase::Paused {
            return Err(ControlError::InvalidPhase { phase: s.phase });
        }
        s.paused = false;
        s.phase = Phase::Running;
        self.cv.notify_all();
        Ok(())
    }

    /// Engine-only helper to publish a lifecycle phase transition and wake waiters.
    pub fn set_phase(&self, phase: Phase) {
        let mut s = self.lock_state();
        s.phase = phase;
        if phase == Phase::Idle || phase == Phase::Faulted {
            s.paused = false;
        }
        self.cv.notify_all();
    }

    /// Waits until `deadline` or an interrupt condition applies to `run_gen`.
    ///
    /// Checks [`classify`] under the mutex before sleeping (no lost wakeups) and
    /// recomputes remaining duration from `clock` on every loop iteration (spurious
    /// wakeups never extend or shorten the deadline).
    pub fn wait_until(&self, clock: &dyn Clock, deadline: Instant, run_gen: u64) -> WaitOutcome {
        let mut s = self.lock_state();
        loop {
            if let Some(outcome) = classify(&s, run_gen) {
                return outcome;
            }
            let now = clock.now();
            if now >= deadline {
                return WaitOutcome::Deadline;
            }
            let remaining = deadline.duration_since(now);
            let (guard, _timeout) = self
                .cv
                .wait_timeout_while(s, remaining, |st| !should_interrupt(st, run_gen))
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
        }
    }

    /// Checks whether automation dispatch is allowed for `run_gen` while holding
    /// `dispatch_gate`, and invokes `f()` only if allowed.
    ///
    /// `state` is unlocked before `f()` executes so `request_cancel` from another thread
    /// remains non-blocking; `dispatch_gate` stays held across `f()` so
    /// `acknowledge_cancel` cannot publish acknowledgment until `f()` finishes.
    pub fn try_dispatch_with_gate<F, R>(&self, run_gen: u64, f: F) -> Result<R, DispatchRefused>
    where
        F: FnOnce() -> R,
    {
        let _gate = self.dispatch_gate.lock().unwrap_or_else(|e| e.into_inner());
        {
            let s = self.lock_state();
            if s.shutdown {
                return Err(DispatchRefused::Shutdown);
            }
            if s.cancelled_gen >= run_gen {
                return Err(DispatchRefused::Cancelled);
            }
            if run_gen == 0 || s.run_gen != run_gen {
                return Err(DispatchRefused::Superseded);
            }
            if s.paused {
                return Err(DispatchRefused::Paused);
            }
            if s.phase != Phase::Running {
                return Err(DispatchRefused::NotRunning { phase: s.phase });
            }
        }
        Ok(f())
    }

    /// Waits for any in-flight gated dispatch to finish, records `acked_gen >= run_gen`,
    /// and notifies waiters. Once this returns, no automation dispatch will begin for
    /// `run_gen` or any older generation.
    pub fn acknowledge_cancel(&self, run_gen: u64) {
        let _gate = self.dispatch_gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.lock_state();
        s.cancelled_gen = s.cancelled_gen.max(run_gen);
        s.acked_gen = s.acked_gen.max(run_gen);
        self.cv.notify_all();
    }

    #[cfg(test)]
    fn notify_spurious(&self) {
        let _s = self.lock_state();
        self.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::clock::MonotonicClock;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn priority_order_shutdown_cancelled_superseded_paused() {
        let mut s = ControlState {
            run_gen: 2,
            cancelled_gen: 0,
            paused: false,
            shutdown: false,
            acked_gen: 0,
            phase: Phase::Running,
        };
        assert_eq!(classify(&s, 2), None);
        assert!(!should_interrupt(&s, 2));

        s.paused = true;
        assert_eq!(classify(&s, 2), Some(WaitOutcome::Paused));
        assert!(should_interrupt(&s, 2));

        // Superseded beats Paused.
        assert_eq!(classify(&s, 1), Some(WaitOutcome::Superseded));

        // Cancelled beats Superseded and Paused.
        s.cancelled_gen = 2;
        assert_eq!(classify(&s, 1), Some(WaitOutcome::Cancelled));

        // Shutdown beats everything.
        s.shutdown = true;
        assert_eq!(classify(&s, 1), Some(WaitOutcome::Shutdown));
    }

    #[test]
    fn lost_wakeup_cancel_before_wait_returns_immediately() {
        let ctl = Control::new();
        let run_gen = ctl.begin_run().unwrap();
        ctl.request_cancel(run_gen);

        let clock = MonotonicClock::new();
        let deadline = clock.now() + Duration::from_secs(10);
        assert_eq!(
            ctl.wait_until(&clock, deadline, run_gen),
            WaitOutcome::Cancelled
        );
    }

    #[test]
    fn spurious_wakeup_still_reaches_deadline() {
        let ctl = Arc::new(Control::new());
        let run_gen = ctl.begin_run().unwrap();
        let clock = MonotonicClock::new();
        let deadline = clock.now() + Duration::from_millis(60);

        let ctl_bg = Arc::clone(&ctl);
        let notifier = thread::spawn(move || {
            thread::sleep(Duration::from_millis(15));
            ctl_bg.notify_spurious();
        });

        let outcome = ctl.wait_until(&clock, deadline, run_gen);
        notifier.join().unwrap();
        assert_eq!(outcome, WaitOutcome::Deadline);
        assert!(clock.now() >= deadline);
    }

    #[test]
    fn cancel_before_dispatch_and_no_dispatch_after_ack() {
        let ctl = Control::new();
        let run_gen = ctl.begin_run().unwrap();

        let mut ran = false;
        assert_eq!(
            ctl.try_dispatch_with_gate(run_gen, || {
                ran = true;
                42
            }),
            Ok(42)
        );
        assert!(ran);

        ctl.request_cancel(run_gen);
        assert_eq!(
            ctl.try_dispatch_with_gate(run_gen, || 1),
            Err(DispatchRefused::Cancelled)
        );

        ctl.acknowledge_cancel(run_gen);
        assert_eq!(ctl.snapshot().acked_gen, run_gen);
        assert_eq!(
            ctl.try_dispatch_with_gate(run_gen, || 1),
            Err(DispatchRefused::Cancelled)
        );
    }

    #[test]
    fn duplicate_cancel_is_idempotent_and_stale_generation_refused() {
        let ctl = Control::new();
        let g1 = ctl.begin_run().unwrap();
        ctl.request_cancel(g1);
        ctl.request_cancel(g1);
        assert_eq!(ctl.snapshot().cancelled_gen, g1);

        ctl.set_phase(Phase::Idle);
        let g2 = ctl.begin_run().unwrap();
        assert!(g2 > g1);

        assert_eq!(
            ctl.try_dispatch_with_gate(g1, || ()),
            Err(DispatchRefused::Cancelled)
        );
        assert!(matches!(
            ctl.request_pause(g1),
            Err(ControlError::StaleGeneration {
                requested: 1,
                current: 2
            })
        ));
        assert!(ctl.request_pause(g2).is_ok());
        assert_eq!(
            ctl.try_dispatch_with_gate(g2, || ()),
            Err(DispatchRefused::Paused)
        );
        assert!(ctl.request_resume(g2).is_ok());
        assert_eq!(ctl.try_dispatch_with_gate(g2, || 7), Ok(7));
    }

    #[test]
    fn begin_run_rejected_unless_idle() {
        let ctl = Control::new();
        let g1 = ctl.begin_run().unwrap();
        assert_eq!(
            ctl.begin_run(),
            Err(ControlError::NotIdle {
                phase: Phase::Running
            })
        );

        ctl.request_pause(g1).unwrap();
        assert_eq!(
            ctl.begin_run(),
            Err(ControlError::NotIdle {
                phase: Phase::Paused
            })
        );

        ctl.set_phase(Phase::Stopping);
        assert_eq!(
            ctl.begin_run(),
            Err(ControlError::NotIdle {
                phase: Phase::Stopping
            })
        );

        ctl.set_phase(Phase::Faulted);
        assert_eq!(
            ctl.begin_run(),
            Err(ControlError::NotIdle {
                phase: Phase::Faulted
            })
        );

        ctl.set_phase(Phase::Idle);
        assert!(ctl.begin_run().is_ok());
    }

    #[test]
    fn multithreaded_cancel_interrupts_active_wait_promptly() {
        let ctl = Arc::new(Control::new());
        let run_gen = ctl.begin_run().unwrap();

        let ctl_waiter = Arc::clone(&ctl);
        let waiter = thread::spawn(move || {
            let clock = MonotonicClock::new();
            let deadline = clock.now() + Duration::from_secs(5);
            ctl_waiter.wait_until(&clock, deadline, run_gen)
        });

        let start = Instant::now();
        thread::sleep(Duration::from_millis(20));
        ctl.request_cancel(run_gen);
        let outcome = waiter.join().unwrap();
        assert_eq!(outcome, WaitOutcome::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
