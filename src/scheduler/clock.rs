#![forbid(unsafe_code)]
//! Monotonic clock trait and deterministic test double.

use std::time::{Duration, Instant};

/// Source of monotonically non-decreasing timestamps for the scheduler.
pub trait Clock {
    fn now(&self) -> Instant;
}

/// Real monotonic clock backed by [`Instant::now`].
#[derive(Debug, Default, Clone, Copy)]
pub struct MonotonicClock;

impl MonotonicClock {
    pub const fn new() -> Self {
        Self
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Deterministic clock for unit tests; never sleeps.
#[derive(Debug, Clone, Copy)]
pub struct FakeClock {
    current: Instant,
}

impl FakeClock {
    pub const fn new(start: Instant) -> Self {
        Self { current: start }
    }

    /// Advances the clock forward by `delta` using checked addition.
    ///
    /// Returns `true` if the timestamp advanced, or `false` if `Instant` would overflow.
    pub fn advance(&mut self, delta: Duration) -> bool {
        if let Some(next) = self.current.checked_add(delta) {
            self.current = next;
            true
        } else {
            false
        }
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_clock_is_monotonic_and_deterministic() {
        let t0 = Instant::now();
        let mut clock = FakeClock::new(t0);
        assert_eq!(clock.now(), t0);

        assert!(clock.advance(Duration::from_millis(250)));
        assert_eq!(clock.now().duration_since(t0), Duration::from_millis(250));

        assert!(clock.advance(Duration::ZERO));
        assert_eq!(clock.now().duration_since(t0), Duration::from_millis(250));

        assert!(!clock.advance(Duration::MAX));
        assert_eq!(clock.now().duration_since(t0), Duration::from_millis(250));
    }

    #[test]
    fn monotonic_clock_does_not_go_backwards() {
        let clock = MonotonicClock::new();
        let a = clock.now();
        let b = clock.now();
        assert!(b >= a);
    }
}
