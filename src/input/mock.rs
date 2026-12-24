#![forbid(unsafe_code)]
//! A deterministic, scripted [`InputSink`] for tests.
//!
//! `MockInput` only records data in memory. It calls no operating-system API and can
//! never generate real input. It does **not** model Windows behavior; it only lets
//! tests exercise the dispatch contract and failure handling.

use std::collections::VecDeque;

use super::event::InputEvent;
use super::sink::{DispatchError, InputSink};

/// What the mock does for one `dispatch` call. When the script is empty the mock
/// accepts everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockOutcome {
    /// Accept the whole batch.
    Accept,
    /// Accept nothing and report [`DispatchError::Failed`].
    Fail,
    /// Accept at most the first `n` events. If `n` covers the batch, it is accepted
    /// fully; otherwise [`DispatchError::Partial`] is reported.
    AcceptFirst(usize),
    /// Report `Partial { accepted: n }` without recording anything as accepted. Used to
    /// simulate a sink that violates the contract (e.g. `n` larger than the batch).
    MalformedReport(usize),
}

#[derive(Debug, Default)]
pub struct MockInput {
    script: VecDeque<MockOutcome>,
    attempted: Vec<InputEvent>,
    accepted: Vec<InputEvent>,
    calls: usize,
}

impl MockInput {
    pub fn new() -> MockInput {
        MockInput::default()
    }

    /// Queues the outcome for a future `dispatch` call (first queued, first used).
    pub fn script(&mut self, outcome: MockOutcome) -> &mut MockInput {
        self.script.push_back(outcome);
        self
    }

    /// Every event ever submitted, in order, whether or not it was accepted.
    pub fn attempted(&self) -> &[InputEvent] {
        &self.attempted
    }

    /// Only events the mock honestly accepted, in order.
    pub fn accepted(&self) -> &[InputEvent] {
        &self.accepted
    }

    /// Number of `dispatch` calls made.
    pub const fn calls(&self) -> usize {
        self.calls
    }

    /// Scripted outcomes not yet consumed.
    pub fn pending_script(&self) -> usize {
        self.script.len()
    }
}

impl InputSink for MockInput {
    fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
        self.calls += 1;
        self.attempted.extend_from_slice(events);
        match self.script.pop_front().unwrap_or(MockOutcome::Accept) {
            MockOutcome::Accept => {
                self.accepted.extend_from_slice(events);
                Ok(())
            }
            MockOutcome::Fail => Err(DispatchError::Failed {
                detail: "mock: scripted failure".to_string(),
            }),
            MockOutcome::AcceptFirst(n) => {
                let n = n.min(events.len());
                self.accepted.extend_from_slice(&events[..n]);
                if n == events.len() {
                    Ok(())
                } else {
                    Err(DispatchError::Partial {
                        accepted: n,
                        detail: "mock: scripted partial acceptance".to_string(),
                    })
                }
            }
            MockOutcome::MalformedReport(n) => Err(DispatchError::Partial {
                accepted: n,
                detail: "mock: scripted malformed report".to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::KeyboardInput;
    use crate::input::key::Key;

    fn down(key: Key) -> InputEvent {
        InputEvent::KeyDown(KeyboardInput::Key(key))
    }

    #[test]
    fn default_accepts_everything() {
        let mut mock = MockInput::new();
        let batch = [down(Key::A), down(Key::B)];
        assert_eq!(mock.dispatch(&batch), Ok(()));
        assert_eq!(mock.attempted(), &batch);
        assert_eq!(mock.accepted(), &batch);
        assert_eq!(mock.calls(), 1);
    }

    #[test]
    fn attempted_and_accepted_are_distinguished() {
        let mut mock = MockInput::new();
        mock.script(MockOutcome::Fail)
            .script(MockOutcome::AcceptFirst(1));
        let first = [down(Key::A)];
        let second = [down(Key::B), down(Key::C)];
        assert!(matches!(
            mock.dispatch(&first),
            Err(DispatchError::Failed { .. })
        ));
        assert!(matches!(
            mock.dispatch(&second),
            Err(DispatchError::Partial { accepted: 1, .. })
        ));
        assert_eq!(
            mock.attempted(),
            &[down(Key::A), down(Key::B), down(Key::C)]
        );
        assert_eq!(mock.accepted(), &[down(Key::B)]);
    }

    #[test]
    fn script_is_consumed_deterministically_in_order() {
        let mut mock = MockInput::new();
        mock.script(MockOutcome::Accept)
            .script(MockOutcome::Fail)
            .script(MockOutcome::Accept);
        let batch = [down(Key::A)];
        assert!(mock.dispatch(&batch).is_ok());
        assert!(mock.dispatch(&batch).is_err());
        assert!(mock.dispatch(&batch).is_ok());
        assert_eq!(mock.pending_script(), 0);
        assert!(mock.dispatch(&batch).is_ok()); // empty script => accept
        assert_eq!(mock.calls(), 4);
    }

    #[test]
    fn accept_first_covering_batch_is_full_success() {
        let mut mock = MockInput::new();
        mock.script(MockOutcome::AcceptFirst(9));
        assert_eq!(mock.dispatch(&[down(Key::A)]), Ok(()));
        assert_eq!(mock.accepted(), &[down(Key::A)]);
    }

    #[test]
    fn malformed_report_records_nothing_as_accepted() {
        let mut mock = MockInput::new();
        mock.script(MockOutcome::MalformedReport(99));
        let err = mock.dispatch(&[down(Key::A)]).unwrap_err();
        assert_eq!(err.claimed_accepted(), 99);
        assert!(mock.accepted().is_empty());
        assert_eq!(mock.attempted().len(), 1);
    }

    // No operating-system input API is reachable from this module: it is
    // `#![forbid(unsafe_code)]`, has no dependencies and only pushes to `Vec`s.
}
