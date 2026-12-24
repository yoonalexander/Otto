#![forbid(unsafe_code)]
//! Held-input ownership tracking and safe cleanup.
//!
//! # Ownership policy
//! [`HeldInputs`] tracks synthetic keyboard inputs that Otto has confirmed were accepted
//! as key-down events and has not yet confirmed as released.
//!
//! - **Conservative ownership:** duplicate key-down requests (pressing an input that is
//!   already tracked as held) and unmatched key-up requests (releasing an input that Otto
//!   does not currently hold) are rejected *before* calling the [`InputSink`].
//! - **No overlapping-hold refcounting:** coordinating overlapping actions belongs to the
//!   automation scheduler in Phase 2, not this tracker.
//! - **Physical input limitation:** tracking synthetic key-down events does **not** grant
//!   exclusive ownership of physical keys. The user may physically hold or release the
//!   same key concurrently, and physical and synthetic input may interact. Otto never
//!   releases unrelated keys it has not tracked. Windows-specific physical-state checks
//!   and their limitations are deferred to P1-4.
//! - **Fail-closed on invalid sink responses:** if a sink reports an impossible
//!   `Partial { accepted, .. }` count (`accepted == 0` or `accepted >= batch.len()`),
//!   the tracker cannot know which events took effect. It conservatively retains any
//!   targeted key-ups as still held, records any targeted key-downs as potentially held,
//!   and returns [`HeldInputError::InvalidSinkResponse`].
//! - **No `Drop`-based dispatch:** automatic panic cleanup and lifecycle integration
//!   belong to P2-3.

use std::fmt;

use super::event::{InputEvent, KeyboardInput, press_events, release_events};
use super::key::KeyChord;
use super::sink::{DispatchError, InputSink};

/// Tracks keyboard inputs currently held by Otto, in acquisition order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeldInputs {
    held: Vec<KeyboardInput>,
}

impl HeldInputs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently tracked held inputs in acquisition order (oldest first).
    pub fn held(&self) -> &[KeyboardInput] {
        &self.held
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_held(&self, input: KeyboardInput) -> bool {
        self.held.contains(&input)
    }

    /// Validates `events` against current ownership, submits them to `sink`, and updates
    /// tracked state strictly from the confirmed accepted prefix.
    ///
    /// An empty slice succeeds without calling `sink`.
    pub fn dispatch(
        &mut self,
        sink: &mut dyn InputSink,
        events: &[InputEvent],
    ) -> Result<(), HeldInputError> {
        if events.is_empty() {
            return Ok(());
        }

        // Validate ownership transitions on a scratch copy before touching the sink so
        // conflicting requests never dispatch partial or unmatched events.
        let mut simulated = self.held.clone();
        for &event in events {
            match event {
                InputEvent::KeyDown(input) => {
                    if simulated.contains(&input) {
                        return Err(HeldInputError::DuplicateKeyDown(input));
                    }
                    simulated.push(input);
                }
                InputEvent::KeyUp(input) => {
                    if let Some(pos) = simulated.iter().position(|&h| h == input) {
                        simulated.remove(pos);
                    } else {
                        return Err(HeldInputError::UnmatchedKeyUp(input));
                    }
                }
            }
        }

        match sink.dispatch(events) {
            Ok(()) => {
                self.held = simulated;
                Ok(())
            }
            Err(DispatchError::Failed { detail }) => {
                // Zero events accepted: tracked state is unchanged.
                Err(HeldInputError::DispatchFailed { detail })
            }
            Err(DispatchError::Partial { accepted, detail }) => {
                if accepted == 0 || accepted >= events.len() {
                    // Contract violation: fail closed. Retain any KeyUp targets as still
                    // held and record any KeyDown targets so cleanup can attempt release.
                    for &event in events {
                        if let InputEvent::KeyDown(input) = event
                            && !self.held.contains(&input)
                        {
                            self.held.push(input);
                        }
                    }
                    return Err(HeldInputError::InvalidSinkResponse {
                        claimed_accepted: accepted,
                        batch_len: events.len(),
                        detail,
                    });
                }

                self.apply_accepted_prefix(&events[..accepted]);
                Err(HeldInputError::PartialDispatch {
                    accepted,
                    total: events.len(),
                    detail,
                })
            }
        }
    }

    /// Expands `chord` into press events and dispatches them through [`Self::dispatch`].
    pub fn press_chord(
        &mut self,
        sink: &mut dyn InputSink,
        chord: KeyChord,
    ) -> Result<(), HeldInputError> {
        let events = press_events(chord);
        self.dispatch(sink, &events)
    }

    /// Expands `chord` into release events and dispatches them through [`Self::dispatch`].
    pub fn release_chord(
        &mut self,
        sink: &mut dyn InputSink,
        chord: KeyChord,
    ) -> Result<(), HeldInputError> {
        let events = release_events(chord);
        self.dispatch(sink, &events)
    }

    /// Attempts to release every currently tracked input in reverse acquisition order.
    ///
    /// - If no inputs are tracked, succeeds immediately without calling `sink`.
    /// - Each tracked input is attempted once as a single `KeyUp` event. If one release
    ///   fails, cleanup continues best-effort with the remaining tracked inputs.
    /// - Only confirmed successful releases are removed from tracking.
    /// - Returns `Err(CleanupError)` whenever any release fails or any tracked input
    ///   remains unresolved, so cleanup can never falsely report success.
    pub fn release_all(&mut self, sink: &mut dyn InputSink) -> Result<CleanupReport, CleanupError> {
        if self.held.is_empty() {
            return Ok(CleanupReport {
                released: Vec::new(),
            });
        }

        // Snapshot in reverse acquisition order (most recently pressed first).
        let targets: Vec<KeyboardInput> = self.held.iter().copied().rev().collect();
        let mut released = Vec::new();
        let mut failures = Vec::new();

        for input in targets {
            let event = [InputEvent::KeyUp(input)];
            match sink.dispatch(&event) {
                Ok(()) => {
                    if let Some(pos) = self.held.iter().position(|&h| h == input) {
                        self.held.remove(pos);
                    }
                    released.push(input);
                }
                Err(DispatchError::Failed { detail }) => {
                    failures.push(CleanupFailure {
                        input,
                        reason: CleanupFailureReason::DispatchFailed { detail },
                    });
                }
                Err(DispatchError::Partial { accepted, detail }) => {
                    // For a 1-event batch, any Partial report (0 or >= 1) violates the
                    // contract. Fail closed: keep `input` tracked as held.
                    failures.push(CleanupFailure {
                        input,
                        reason: CleanupFailureReason::InvalidSinkResponse {
                            claimed_accepted: accepted,
                            detail,
                        },
                    });
                }
            }
        }

        if failures.is_empty() && self.held.is_empty() {
            Ok(CleanupReport { released })
        } else {
            Err(CleanupError {
                released,
                failures,
                remaining: self.held.clone(),
            })
        }
    }

    fn apply_accepted_prefix(&mut self, prefix: &[InputEvent]) {
        for &event in prefix {
            match event {
                InputEvent::KeyDown(input) => {
                    if !self.held.contains(&input) {
                        self.held.push(input);
                    }
                }
                InputEvent::KeyUp(input) => {
                    if let Some(pos) = self.held.iter().position(|&h| h == input) {
                        self.held.remove(pos);
                    }
                }
            }
        }
    }
}

/// Errors from [`HeldInputs::dispatch`], [`HeldInputs::press_chord`] or
/// [`HeldInputs::release_chord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldInputError {
    /// Attempted to press an input that is already tracked as held.
    DuplicateKeyDown(KeyboardInput),
    /// Attempted to release an input that is not currently tracked as held.
    UnmatchedKeyUp(KeyboardInput),
    /// The sink rejected the entire batch (0 events accepted).
    DispatchFailed { detail: String },
    /// The sink accepted only the first `accepted` of `total` events.
    PartialDispatch {
        accepted: usize,
        total: usize,
        detail: String,
    },
    /// The sink returned an impossible accepted count (`0` or `>= batch_len`).
    /// State was updated fail-closed.
    InvalidSinkResponse {
        claimed_accepted: usize,
        batch_len: usize,
        detail: String,
    },
}

impl fmt::Display for HeldInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeldInputError::DuplicateKeyDown(input) => {
                write!(f, "{input} is already held by Otto.")
            }
            HeldInputError::UnmatchedKeyUp(input) => {
                write!(f, "Cannot release {input} because Otto is not holding it.")
            }
            HeldInputError::DispatchFailed { detail } => {
                write!(f, "Input dispatch failed (0 events accepted): {detail}")
            }
            HeldInputError::PartialDispatch {
                accepted,
                total,
                detail,
            } => write!(
                f,
                "Partial input dispatch ({accepted} of {total} events accepted): {detail}"
            ),
            HeldInputError::InvalidSinkResponse {
                claimed_accepted,
                batch_len,
                detail,
            } => write!(
                f,
                "Input sink returned invalid accepted count {claimed_accepted} for batch of {batch_len}: {detail}"
            ),
        }
    }
}

impl std::error::Error for HeldInputError {}

/// Successful result of [`HeldInputs::release_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    /// Inputs released, in the order they were released (reverse acquisition order).
    pub released: Vec<KeyboardInput>,
}

/// One input that could not be released during [`HeldInputs::release_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFailure {
    pub input: KeyboardInput,
    pub reason: CleanupFailureReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupFailureReason {
    DispatchFailed {
        detail: String,
    },
    InvalidSinkResponse {
        claimed_accepted: usize,
        detail: String,
    },
}

/// Returned by [`HeldInputs::release_all`] when one or more held inputs could not be
/// confirmed released. Unresolved inputs remain tracked in [`HeldInputs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupError {
    /// Inputs confirmed released during this attempt, in release order.
    pub released: Vec<KeyboardInput>,
    /// Inputs whose release failed or returned an invalid sink response.
    pub failures: Vec<CleanupFailure>,
    /// Inputs still tracked as held after this attempt (in acquisition order).
    pub remaining: Vec<KeyboardInput>,
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Incomplete input cleanup: released {}, failed {}, {} still held",
            self.released.len(),
            self.failures.len(),
            self.remaining.len()
        )
    }
}

impl std::error::Error for CleanupError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::InputEvent::{KeyDown, KeyUp};
    use crate::input::key::{Key, Modifier};
    use crate::input::mock::{MockInput, MockOutcome};

    fn k(key: Key) -> KeyboardInput {
        KeyboardInput::Key(key)
    }
    fn m(modifier: Modifier) -> KeyboardInput {
        KeyboardInput::Modifier(modifier)
    }

    #[test]
    fn successful_key_down_and_key_up_tracking() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();

        assert_eq!(held.press_chord(&mut mock, chord), Ok(()));
        assert_eq!(
            held.held(),
            &[m(Modifier::LeftCtrl), m(Modifier::LeftShift), k(Key::S)]
        );
        assert!(held.is_held(k(Key::S)));

        assert_eq!(held.release_chord(&mut mock, chord), Ok(()));
        assert!(held.is_empty());
        assert_eq!(
            mock.accepted(),
            &[
                KeyDown(m(Modifier::LeftCtrl)),
                KeyDown(m(Modifier::LeftShift)),
                KeyDown(k(Key::S)),
                KeyUp(k(Key::S)),
                KeyUp(m(Modifier::LeftShift)),
                KeyUp(m(Modifier::LeftCtrl)),
            ]
        );
    }

    #[test]
    fn complete_dispatch_failure_leaves_tracker_unchanged() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        mock.script(MockOutcome::Fail);

        let chord = KeyChord::new(&[Modifier::LeftCtrl], Key::C).unwrap();
        let err = held.press_chord(&mut mock, chord).unwrap_err();
        assert!(matches!(err, HeldInputError::DispatchFailed { .. }));
        assert!(held.is_empty());
        assert_eq!(mock.attempted().len(), 2);
        assert!(mock.accepted().is_empty());
    }

    #[test]
    fn partial_dispatch_after_one_modifier_tracks_only_accepted_prefix() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        mock.script(MockOutcome::AcceptFirst(1));

        let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
        let err = held.press_chord(&mut mock, chord).unwrap_err();
        assert_eq!(
            err,
            HeldInputError::PartialDispatch {
                accepted: 1,
                total: 3,
                detail: "mock: scripted partial acceptance".to_string(),
            }
        );
        assert_eq!(held.held(), &[m(Modifier::LeftCtrl)]);
        assert_eq!(mock.accepted(), &[KeyDown(m(Modifier::LeftCtrl))]);
    }

    #[test]
    fn partial_dispatch_after_multiple_modifiers_tracks_only_accepted_prefix() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        mock.script(MockOutcome::AcceptFirst(2));

        let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
        let err = held.press_chord(&mut mock, chord).unwrap_err();
        assert!(matches!(
            err,
            HeldInputError::PartialDispatch {
                accepted: 2,
                total: 3,
                ..
            }
        ));
        assert_eq!(
            held.held(),
            &[m(Modifier::LeftCtrl), m(Modifier::LeftShift)]
        );
    }

    #[test]
    fn partial_dispatch_during_release_removes_only_confirmed_releases() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();

        held.press_chord(&mut mock, chord).unwrap();
        // Release order is S up, LeftShift up, LeftCtrl up; accept only S up.
        mock.script(MockOutcome::AcceptFirst(1));
        let err = held.release_chord(&mut mock, chord).unwrap_err();
        assert!(matches!(
            err,
            HeldInputError::PartialDispatch {
                accepted: 1,
                total: 3,
                ..
            }
        ));
        assert_eq!(
            held.held(),
            &[m(Modifier::LeftCtrl), m(Modifier::LeftShift)]
        );
    }

    #[test]
    fn duplicate_key_down_is_rejected_without_calling_sink() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        held.press_chord(&mut mock, KeyChord::key(Key::A)).unwrap();
        let calls_before = mock.calls();

        let err = held
            .press_chord(&mut mock, KeyChord::key(Key::A))
            .unwrap_err();
        assert_eq!(err, HeldInputError::DuplicateKeyDown(k(Key::A)));
        assert_eq!(mock.calls(), calls_before);
        assert_eq!(held.held(), &[k(Key::A)]);
    }

    #[test]
    fn unmatched_key_up_is_rejected_without_calling_sink() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();

        let err = held
            .release_chord(&mut mock, KeyChord::key(Key::Space))
            .unwrap_err();
        assert_eq!(err, HeldInputError::UnmatchedKeyUp(k(Key::Space)));
        assert_eq!(mock.calls(), 0);
        assert!(held.is_empty());
    }

    #[test]
    fn invalid_accepted_count_fails_closed_without_panicking() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        // Press batch of 2, sink falsely claims 5 accepted.
        mock.script(MockOutcome::MalformedReport(5));
        let chord = KeyChord::new(&[Modifier::LeftCtrl], Key::C).unwrap();
        let err = held.press_chord(&mut mock, chord).unwrap_err();
        assert_eq!(
            err,
            HeldInputError::InvalidSinkResponse {
                claimed_accepted: 5,
                batch_len: 2,
                detail: "mock: scripted malformed report".to_string(),
            }
        );
        // Fail-closed: both KeyDown targets are tracked so cleanup will release them.
        assert_eq!(held.held(), &[m(Modifier::LeftCtrl), k(Key::C)]);

        // Release batch of 2, sink falsely claims 0 accepted via Partial.
        mock.script(MockOutcome::MalformedReport(0));
        let err = held.release_chord(&mut mock, chord).unwrap_err();
        assert!(matches!(
            err,
            HeldInputError::InvalidSinkResponse {
                claimed_accepted: 0,
                batch_len: 2,
                ..
            }
        ));
        // Fail-closed: nothing is removed because release was not confirmed.
        assert_eq!(held.held(), &[m(Modifier::LeftCtrl), k(Key::C)]);
    }

    #[test]
    fn cleanup_releases_only_tracked_inputs_in_reverse_acquisition_order() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        held.press_chord(&mut mock, KeyChord::modifier(Modifier::LeftCtrl))
            .unwrap();
        held.press_chord(&mut mock, KeyChord::key(Key::A)).unwrap();
        held.press_chord(&mut mock, KeyChord::key(Key::B)).unwrap();

        let report = held.release_all(&mut mock).unwrap();
        assert_eq!(
            report.released,
            vec![k(Key::B), k(Key::A), m(Modifier::LeftCtrl)]
        );
        assert!(held.is_empty());
        assert_eq!(
            &mock.accepted()[3..],
            &[
                KeyUp(k(Key::B)),
                KeyUp(k(Key::A)),
                KeyUp(m(Modifier::LeftCtrl)),
            ]
        );
    }

    #[test]
    fn cleanup_of_empty_tracker_succeeds_without_dispatching() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        let report = held.release_all(&mut mock).unwrap();
        assert!(report.released.is_empty());
        assert_eq!(mock.calls(), 0);
    }

    #[test]
    fn repeated_successful_cleanup_is_safe_and_no_ops_second_time() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        held.press_chord(&mut mock, KeyChord::key(Key::Space))
            .unwrap();

        assert_eq!(
            held.release_all(&mut mock).unwrap().released,
            vec![k(Key::Space)]
        );
        let calls_after_first = mock.calls();

        assert!(held.release_all(&mut mock).unwrap().released.is_empty());
        assert_eq!(mock.calls(), calls_after_first);
    }

    #[test]
    fn complete_cleanup_failure_preserves_all_held_inputs() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        let chord = KeyChord::new(&[Modifier::LeftCtrl], Key::C).unwrap();
        held.press_chord(&mut mock, chord).unwrap();

        mock.script(MockOutcome::Fail).script(MockOutcome::Fail);
        let err = held.release_all(&mut mock).unwrap_err();
        assert!(err.released.is_empty());
        assert_eq!(err.failures.len(), 2);
        assert_eq!(err.remaining, vec![m(Modifier::LeftCtrl), k(Key::C)]);
        assert_eq!(held.held(), &[m(Modifier::LeftCtrl), k(Key::C)]);
    }

    #[test]
    fn partial_cleanup_failure_continues_and_subsequent_cleanup_releases_remaining() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
        held.press_chord(&mut mock, chord).unwrap();

        // Reverse order is S, LeftShift, LeftCtrl.
        // Fail S, accept LeftShift, fail LeftCtrl.
        mock.script(MockOutcome::Fail)
            .script(MockOutcome::Accept)
            .script(MockOutcome::Fail);

        let err = held.release_all(&mut mock).unwrap_err();
        assert_eq!(err.released, vec![m(Modifier::LeftShift)]);
        assert_eq!(err.failures.len(), 2);
        assert_eq!(err.failures[0].input, k(Key::S));
        assert_eq!(err.failures[1].input, m(Modifier::LeftCtrl));
        assert_eq!(err.remaining, vec![m(Modifier::LeftCtrl), k(Key::S)]);
        assert_eq!(held.held(), &[m(Modifier::LeftCtrl), k(Key::S)]);

        // Subsequent explicit cleanup succeeds for the remaining two (S, then LeftCtrl).
        let report = held.release_all(&mut mock).unwrap();
        assert_eq!(report.released, vec![k(Key::S), m(Modifier::LeftCtrl)]);
        assert!(held.is_empty());
    }

    #[test]
    fn cleanup_with_malformed_sink_response_never_reports_success() {
        let mut held = HeldInputs::new();
        let mut mock = MockInput::new();
        held.press_chord(&mut mock, KeyChord::key(Key::F5)).unwrap();

        mock.script(MockOutcome::MalformedReport(1));
        let err = held.release_all(&mut mock).unwrap_err();
        assert!(err.released.is_empty());
        assert_eq!(err.remaining, vec![k(Key::F5)]);
        assert_eq!(held.held(), &[k(Key::F5)]);
        assert!(matches!(
            err.failures[0].reason,
            CleanupFailureReason::InvalidSinkResponse {
                claimed_accepted: 1,
                ..
            }
        ));
    }
}
