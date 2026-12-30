#![forbid(unsafe_code)]
//! Platform-independent mouse model, validation, dispatch trait, and held-button tracking.
//!
//! Mirrors the keyboard contracts in [`super::keyboard`], [`super::sink`], and
//! [`super::held`]: zero Win32 types, conservative ownership, fail-closed on invalid sink
//! responses, and best-effort reverse-order cleanup.

use std::fmt;
use std::time::Duration;

use super::keyboard::MAX_HOLD;
use super::sink::DispatchError;

/// A standard mouse button, including side buttons (`Mouse 4` / `X1` and `Mouse 5` / `X2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl MouseButton {
    /// All supported mouse buttons in canonical order.
    pub const ALL: [MouseButton; 5] = [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::X1,
        MouseButton::X2,
    ];

    /// Human-readable label, e.g. `"Left"`, `"Mouse 4"`, `"Mouse 5"`.
    pub const fn label(self) -> &'static str {
        match self {
            MouseButton::Left => "Left",
            MouseButton::Right => "Right",
            MouseButton::Middle => "Middle",
            MouseButton::X1 => "Mouse 4",
            MouseButton::X2 => "Mouse 5",
        }
    }

    /// Parses a mouse button label or common alias (case-insensitive).
    pub fn parse_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "left" => Some(MouseButton::Left),
            "right" => Some(MouseButton::Right),
            "middle" => Some(MouseButton::Middle),
            "mouse 4" | "mouse4" | "x1" | "xbutton1" | "button 4" => Some(MouseButton::X1),
            "mouse 5" | "mouse5" | "x2" | "xbutton2" | "button 5" => Some(MouseButton::X2),
            _ => None,
        }
    }
}

impl fmt::Display for MouseButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Target cursor position for a mouse action.
///
/// Fixed coordinates are in virtual-desktop pixels and may be negative on multi-monitor
/// layouts where a secondary monitor sits left of or above the primary display.
/// Relative coordinates are signed pixel offsets from the current cursor position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MousePosition {
    /// Click at the cursor's current location without moving it.
    Current,
    /// Move to virtual-desktop pixel `(x, y)` before clicking.
    Fixed { x: i32, y: i32 },
    /// Move by `(dx, dy)` pixels relative to the current cursor position before clicking.
    Relative { dx: i32, dy: i32 },
}

impl fmt::Display for MousePosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MousePosition::Current => f.write_str("current position"),
            MousePosition::Fixed { x, y } => write!(f, "({x}, {y})"),
            MousePosition::Relative { dx, dy } => write!(f, "relative ({dx:+}, {dy:+}) px"),
        }
    }
}

/// Structured validation failure for mouse actions.
#[derive(Debug, Clone, PartialEq)]
pub enum MouseValidationError {
    /// The hold duration exceeds [`MAX_HOLD`].
    HoldTooLong { requested: Duration, max: Duration },
    /// The hold duration was negative, NaN, infinite, or too large to represent.
    HoldNotRepresentable { seconds: f64 },
}

impl fmt::Display for MouseValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MouseValidationError::HoldTooLong { requested, max } => write!(
                f,
                "The mouse hold time {requested:?} is longer than the maximum of {max:?}."
            ),
            MouseValidationError::HoldNotRepresentable { seconds } => write!(
                f,
                "The mouse hold time {seconds} seconds is not valid. Enter a finite number of seconds that is zero or more."
            ),
        }
    }
}

impl std::error::Error for MouseValidationError {}

/// A validated mouse click operation.
///
/// Repeat counts, intervals, delays, and lifecycle state belong to `automation`/`scheduler`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MouseAction {
    button: MouseButton,
    position: MousePosition,
    hold: Duration,
    restore_cursor: bool,
}

impl MouseAction {
    /// An ordinary click (zero hold) with optional cursor restoration.
    pub const fn click(button: MouseButton, position: MousePosition, restore_cursor: bool) -> Self {
        Self {
            button,
            position,
            hold: Duration::ZERO,
            restore_cursor,
        }
    }

    /// Click and hold for `hold`, bounded by [`MAX_HOLD`].
    pub fn with_hold(
        button: MouseButton,
        position: MousePosition,
        hold: Duration,
        restore_cursor: bool,
    ) -> Result<Self, MouseValidationError> {
        if hold > MAX_HOLD {
            return Err(MouseValidationError::HoldTooLong {
                requested: hold,
                max: MAX_HOLD,
            });
        }
        Ok(Self {
            button,
            position,
            hold,
            restore_cursor,
        })
    }

    /// Like [`Self::with_hold`] for user-entered fractional seconds.
    pub fn with_hold_secs_f64(
        button: MouseButton,
        position: MousePosition,
        seconds: f64,
        restore_cursor: bool,
    ) -> Result<Self, MouseValidationError> {
        let hold = Duration::try_from_secs_f64(seconds)
            .map_err(|_| MouseValidationError::HoldNotRepresentable { seconds })?;
        Self::with_hold(button, position, hold, restore_cursor)
    }

    pub const fn button(&self) -> MouseButton {
        self.button
    }

    pub const fn position(&self) -> MousePosition {
        self.position
    }

    pub const fn hold(&self) -> Duration {
        self.hold
    }

    pub const fn restore_cursor(&self) -> bool {
        self.restore_cursor
    }
}

impl fmt::Display for MouseAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} click at {}", self.button, self.position)?;
        if !self.hold.is_zero() {
            write!(f, " (hold {:?})", self.hold)?;
        }
        if self.restore_cursor {
            f.write_str(" [restore cursor]")?;
        }
        Ok(())
    }
}

/// A single mouse transition, move, or scroll-wheel event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseEvent {
    ButtonDown(MouseButton),
    ButtonUp(MouseButton),
    MoveTo { x: i32, y: i32 },
    MoveRelative { dx: i32, dy: i32 },
    ScrollVertical { delta: i32 },
    ScrollHorizontal { delta: i32 },
}

impl fmt::Display for MouseEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MouseEvent::ButtonDown(b) => write!(f, "{b} button down"),
            MouseEvent::ButtonUp(b) => write!(f, "{b} button up"),
            MouseEvent::MoveTo { x, y } => write!(f, "move to ({x}, {y})"),
            MouseEvent::MoveRelative { dx, dy } => write!(f, "move relative ({dx:+}, {dy:+}) px"),
            MouseEvent::ScrollVertical { delta } => write!(f, "scroll vertical ({delta:+})"),
            MouseEvent::ScrollHorizontal { delta } => write!(f, "scroll horizontal ({delta:+})"),
        }
    }
}

/// Default per-axis pixel tolerance for deciding whether the user physically moved
/// the pointer during a fixed-position click/hold.
pub const RESTORE_CURSOR_TOLERANCE_PX: u32 = 2;

/// Default smooth interpolation duration for a mouse drag action.
pub const DEFAULT_DRAG_DURATION_MS: u64 = 300;
/// Maximum allowed duration for a single mouse drag action (60 s).
pub const MAX_DRAG_DURATION_MS: u64 = 60_000;
/// Default number of interpolation steps during a mouse drag action.
pub const DEFAULT_DRAG_STEPS: u32 = 15;
/// Maximum allowed interpolation steps during a mouse drag action.
pub const MAX_DRAG_STEPS: u32 = 200;

/// Linearly interpolates between `start` and `end` at `step` of `total_steps`
/// using `i64` arithmetic so extreme pixel coordinates cannot overflow.
pub fn interpolate_point(
    start: (i32, i32),
    end: (i32, i32),
    step: u32,
    total_steps: u32,
) -> (i32, i32) {
    if total_steps == 0 || step >= total_steps {
        return end;
    }
    let s = i64::from(step);
    let t = i64::from(total_steps);
    let x = i64::from(start.0) + ((i64::from(end.0) - i64::from(start.0)) * s) / t;
    let y = i64::from(start.1) + ((i64::from(end.1) - i64::from(start.1)) * s) / t;
    (x as i32, y as i32)
}

/// Decides whether Otto should restore the cursor after a click.
///
/// Returns `true` only when `current_pos` is still within `tolerance_px` (per axis) of
/// `expected_target`. If the user physically moved the pointer further away during the
/// click/hold, Otto avoids overriding that movement.
pub fn should_restore_cursor(
    expected_target: (i32, i32),
    current_pos: (i32, i32),
    tolerance_px: u32,
) -> bool {
    let dx = (i64::from(current_pos.0) - i64::from(expected_target.0)).unsigned_abs();
    let dy = (i64::from(current_pos.1) - i64::from(expected_target.1)).unsigned_abs();
    let tol = u64::from(tolerance_px);
    dx <= tol && dy <= tol
}

/// A destination for mouse events (the Win32 backend in production, a mock in tests).
///
/// Shares the exact [`DispatchError`] contract with [`super::sink::InputSink`]:
/// - `Ok(())` means every event in the batch was accepted.
/// - `Err(DispatchError::Failed { .. })` means zero events were accepted.
/// - `Err(DispatchError::Partial { accepted, .. })` means the first `accepted` events were
///   accepted (`0 < accepted < events.len()`).
/// - Sinks must not retry internally.
pub trait MouseSink {
    fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError>;

    /// Returns the current virtual-desktop cursor position in physical pixels, if available.
    fn cursor_pos(&self) -> Option<(i32, i32)> {
        None
    }
}

/// Tracks mouse buttons currently held by Otto, in acquisition order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeldMouseButtons {
    held: Vec<MouseButton>,
}

impl HeldMouseButtons {
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently tracked held buttons in acquisition order (oldest first).
    pub fn held(&self) -> &[MouseButton] {
        &self.held
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_held(&self, button: MouseButton) -> bool {
        self.held.contains(&button)
    }

    /// Validates button ownership on a scratch copy, dispatches `events` to `sink`, and
    /// updates tracked state strictly from the confirmed accepted prefix.
    ///
    /// An empty slice succeeds without calling `sink`. `MoveTo` events do not alter button
    /// ownership.
    pub fn dispatch(
        &mut self,
        sink: &mut dyn MouseSink,
        events: &[MouseEvent],
    ) -> Result<(), HeldMouseError> {
        if events.is_empty() {
            return Ok(());
        }

        let mut simulated = self.held.clone();
        for &event in events {
            match event {
                MouseEvent::ButtonDown(button) => {
                    if simulated.contains(&button) {
                        return Err(HeldMouseError::DuplicateButtonDown(button));
                    }
                    simulated.push(button);
                }
                MouseEvent::ButtonUp(button) => {
                    if let Some(pos) = simulated.iter().position(|&b| b == button) {
                        simulated.remove(pos);
                    } else {
                        return Err(HeldMouseError::UnmatchedButtonUp(button));
                    }
                }
                MouseEvent::MoveTo { .. }
                | MouseEvent::MoveRelative { .. }
                | MouseEvent::ScrollVertical { .. }
                | MouseEvent::ScrollHorizontal { .. } => {}
            }
        }

        match sink.dispatch(events) {
            Ok(()) => {
                self.held = simulated;
                Ok(())
            }
            Err(DispatchError::Failed { detail }) => Err(HeldMouseError::DispatchFailed { detail }),
            Err(DispatchError::Partial { accepted, detail }) => {
                if accepted == 0 || accepted >= events.len() {
                    // Fail closed: keep any ButtonUp targets as still held and record any
                    // ButtonDown targets as potentially held.
                    for &event in events {
                        if let MouseEvent::ButtonDown(button) = event
                            && !self.held.contains(&button)
                        {
                            self.held.push(button);
                        }
                    }
                    return Err(HeldMouseError::InvalidSinkResponse {
                        claimed_accepted: accepted,
                        batch_len: events.len(),
                        detail,
                    });
                }

                self.apply_accepted_prefix(&events[..accepted]);
                Err(HeldMouseError::PartialDispatch {
                    accepted,
                    total: events.len(),
                    detail,
                })
            }
        }
    }

    /// Attempts to release every tracked button in reverse acquisition order.
    ///
    /// Continues best-effort on individual failures and only removes buttons confirmed
    /// released. Calling `release_all` again retries the remaining buttons.
    pub fn release_all(
        &mut self,
        sink: &mut dyn MouseSink,
    ) -> Result<MouseCleanupReport, MouseCleanupError> {
        if self.held.is_empty() {
            return Ok(MouseCleanupReport {
                released: Vec::new(),
            });
        }

        let targets: Vec<MouseButton> = self.held.iter().copied().rev().collect();
        let mut released = Vec::new();
        let mut failures = Vec::new();

        for button in targets {
            let event = [MouseEvent::ButtonUp(button)];
            match sink.dispatch(&event) {
                Ok(()) => {
                    if let Some(pos) = self.held.iter().position(|&b| b == button) {
                        self.held.remove(pos);
                    }
                    released.push(button);
                }
                Err(DispatchError::Failed { detail }) => {
                    failures.push(MouseCleanupFailure {
                        button,
                        reason: MouseCleanupFailureReason::DispatchFailed { detail },
                    });
                }
                Err(DispatchError::Partial { accepted, detail }) => {
                    failures.push(MouseCleanupFailure {
                        button,
                        reason: MouseCleanupFailureReason::InvalidSinkResponse {
                            claimed_accepted: accepted,
                            detail,
                        },
                    });
                }
            }
        }

        if failures.is_empty() && self.held.is_empty() {
            Ok(MouseCleanupReport { released })
        } else {
            Err(MouseCleanupError {
                released,
                failures,
                remaining: self.held.clone(),
            })
        }
    }

    fn apply_accepted_prefix(&mut self, prefix: &[MouseEvent]) {
        for &event in prefix {
            match event {
                MouseEvent::ButtonDown(button) => {
                    if !self.held.contains(&button) {
                        self.held.push(button);
                    }
                }
                MouseEvent::ButtonUp(button) => {
                    if let Some(pos) = self.held.iter().position(|&b| b == button) {
                        self.held.remove(pos);
                    }
                }
                MouseEvent::MoveTo { .. }
                | MouseEvent::MoveRelative { .. }
                | MouseEvent::ScrollVertical { .. }
                | MouseEvent::ScrollHorizontal { .. } => {}
            }
        }
    }
}

/// Errors from [`HeldMouseButtons::dispatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldMouseError {
    DuplicateButtonDown(MouseButton),
    UnmatchedButtonUp(MouseButton),
    DispatchFailed {
        detail: String,
    },
    PartialDispatch {
        accepted: usize,
        total: usize,
        detail: String,
    },
    InvalidSinkResponse {
        claimed_accepted: usize,
        batch_len: usize,
        detail: String,
    },
}

impl fmt::Display for HeldMouseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeldMouseError::DuplicateButtonDown(b) => {
                write!(f, "{b} mouse button is already held by Otto.")
            }
            HeldMouseError::UnmatchedButtonUp(b) => {
                write!(
                    f,
                    "Cannot release {b} mouse button because Otto is not holding it."
                )
            }
            HeldMouseError::DispatchFailed { detail } => {
                write!(f, "Mouse dispatch failed (0 events accepted): {detail}")
            }
            HeldMouseError::PartialDispatch {
                accepted,
                total,
                detail,
            } => write!(
                f,
                "Partial mouse dispatch ({accepted} of {total} events accepted): {detail}"
            ),
            HeldMouseError::InvalidSinkResponse {
                claimed_accepted,
                batch_len,
                detail,
            } => write!(
                f,
                "Mouse sink returned invalid accepted count {claimed_accepted} for batch of {batch_len}: {detail}"
            ),
        }
    }
}

impl std::error::Error for HeldMouseError {}

/// Successful result of [`HeldMouseButtons::release_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseCleanupReport {
    pub released: Vec<MouseButton>,
}

/// One button that could not be released during [`HeldMouseButtons::release_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseCleanupFailure {
    pub button: MouseButton,
    pub reason: MouseCleanupFailureReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MouseCleanupFailureReason {
    DispatchFailed {
        detail: String,
    },
    InvalidSinkResponse {
        claimed_accepted: usize,
        detail: String,
    },
}

/// Returned by [`HeldMouseButtons::release_all`] when one or more buttons remain unresolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseCleanupError {
    pub released: Vec<MouseButton>,
    pub failures: Vec<MouseCleanupFailure>,
    pub remaining: Vec<MouseButton>,
}

impl fmt::Display for MouseCleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Incomplete mouse cleanup: released {}, failed {}, {} still held",
            self.released.len(),
            self.failures.len(),
            self.remaining.len()
        )
    }
}

impl std::error::Error for MouseCleanupError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct ScriptedMouseSink {
        outcomes: VecDeque<Result<(), DispatchError>>,
        calls: usize,
        attempted: Vec<MouseEvent>,
    }

    impl ScriptedMouseSink {
        fn new() -> Self {
            Self {
                outcomes: VecDeque::new(),
                calls: 0,
                attempted: Vec::new(),
            }
        }

        fn push(&mut self, outcome: Result<(), DispatchError>) -> &mut Self {
            self.outcomes.push_back(outcome);
            self
        }
    }

    impl MouseSink for ScriptedMouseSink {
        fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
            self.calls += 1;
            self.attempted.extend_from_slice(events);
            self.outcomes.pop_front().unwrap_or(Ok(()))
        }
    }

    #[test]
    fn button_labels_and_positions() {
        assert_eq!(MouseButton::Left.label(), "Left");
        assert_eq!(MouseButton::Right.label(), "Right");
        assert_eq!(MouseButton::Middle.label(), "Middle");
        assert_eq!(MousePosition::Current.to_string(), "current position");
        assert_eq!(
            MousePosition::Fixed { x: -1920, y: -100 }.to_string(),
            "(-1920, -100)"
        );
    }

    #[test]
    fn mouse_action_validation_and_labels() {
        let a = MouseAction::click(MouseButton::Left, MousePosition::Current, false);
        assert_eq!(a.hold(), Duration::ZERO);
        assert!(!a.restore_cursor());
        assert_eq!(a.to_string(), "Left click at current position");

        let b = MouseAction::with_hold(
            MouseButton::Right,
            MousePosition::Fixed { x: -50, y: 200 },
            MAX_HOLD,
            true,
        )
        .unwrap();
        assert!(b.restore_cursor());
        assert_eq!(b.hold(), MAX_HOLD);
        assert!(b.to_string().contains("(-50, 200)"));
        assert!(b.to_string().contains("[restore cursor]"));

        let over = MAX_HOLD + Duration::from_nanos(1);
        assert_eq!(
            MouseAction::with_hold(MouseButton::Left, MousePosition::Current, over, false)
                .unwrap_err(),
            MouseValidationError::HoldTooLong {
                requested: over,
                max: MAX_HOLD
            }
        );

        assert!(matches!(
            MouseAction::with_hold(
                MouseButton::Left,
                MousePosition::Current,
                Duration::MAX,
                false
            )
            .unwrap_err(),
            MouseValidationError::HoldTooLong { .. }
        ));

        for bad in [-0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            assert!(matches!(
                MouseAction::with_hold_secs_f64(
                    MouseButton::Middle,
                    MousePosition::Current,
                    bad,
                    false
                )
                .unwrap_err(),
                MouseValidationError::HoldNotRepresentable { .. }
            ));
        }

        let frac = MouseAction::with_hold_secs_f64(
            MouseButton::Middle,
            MousePosition::Current,
            0.25,
            false,
        )
        .unwrap();
        assert_eq!(frac.hold(), Duration::from_millis(250));
    }

    #[test]
    fn held_mouse_tracks_normal_sequence_and_moves() {
        let mut held = HeldMouseButtons::new();
        let mut sink = ScriptedMouseSink::new();

        held.dispatch(
            &mut sink,
            &[
                MouseEvent::MoveTo { x: -100, y: 50 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonDown(MouseButton::Right),
            ],
        )
        .unwrap();
        assert_eq!(held.held(), &[MouseButton::Left, MouseButton::Right]);
        assert!(held.is_held(MouseButton::Left));

        held.dispatch(&mut sink, &[MouseEvent::ButtonUp(MouseButton::Right)])
            .unwrap();
        assert_eq!(held.held(), &[MouseButton::Left]);
        held.dispatch(&mut sink, &[MouseEvent::ButtonUp(MouseButton::Left)])
            .unwrap();
        assert!(held.is_empty());
    }

    #[test]
    fn held_mouse_rejects_duplicate_and_unmatched_without_calling_sink() {
        let mut held = HeldMouseButtons::new();
        let mut sink = ScriptedMouseSink::new();

        assert_eq!(
            held.dispatch(&mut sink, &[MouseEvent::ButtonUp(MouseButton::Left)])
                .unwrap_err(),
            HeldMouseError::UnmatchedButtonUp(MouseButton::Left)
        );
        assert_eq!(sink.calls, 0);

        held.dispatch(&mut sink, &[MouseEvent::ButtonDown(MouseButton::Left)])
            .unwrap();
        let calls = sink.calls;
        assert_eq!(
            held.dispatch(&mut sink, &[MouseEvent::ButtonDown(MouseButton::Left)])
                .unwrap_err(),
            HeldMouseError::DuplicateButtonDown(MouseButton::Left)
        );
        assert_eq!(sink.calls, calls);
    }

    #[test]
    fn held_mouse_handles_partial_and_invalid_sink_responses() {
        let mut held = HeldMouseButtons::new();
        let mut sink = ScriptedMouseSink::new();

        // Accept MoveTo + Left down, fail Right down.
        sink.push(Err(DispatchError::Partial {
            accepted: 2,
            detail: "partial".to_string(),
        }));
        let err = held
            .dispatch(
                &mut sink,
                &[
                    MouseEvent::MoveTo { x: 10, y: 20 },
                    MouseEvent::ButtonDown(MouseButton::Left),
                    MouseEvent::ButtonDown(MouseButton::Right),
                ],
            )
            .unwrap_err();
        assert!(matches!(
            err,
            HeldMouseError::PartialDispatch {
                accepted: 2,
                total: 3,
                ..
            }
        ));
        assert_eq!(held.held(), &[MouseButton::Left]);

        // Invalid count (> len) on ButtonDown fails closed by tracking targeted down.
        sink.push(Err(DispatchError::Partial {
            accepted: 9,
            detail: "invalid".to_string(),
        }));
        let err = held
            .dispatch(&mut sink, &[MouseEvent::ButtonDown(MouseButton::Middle)])
            .unwrap_err();
        assert!(matches!(
            err,
            HeldMouseError::InvalidSinkResponse {
                claimed_accepted: 9,
                batch_len: 1,
                ..
            }
        ));
        assert_eq!(held.held(), &[MouseButton::Left, MouseButton::Middle]);

        // Invalid count (0 via Partial) on ButtonUp retains button as held.
        sink.push(Err(DispatchError::Partial {
            accepted: 0,
            detail: "invalid zero".to_string(),
        }));
        let err = held
            .dispatch(&mut sink, &[MouseEvent::ButtonUp(MouseButton::Left)])
            .unwrap_err();
        assert!(matches!(err, HeldMouseError::InvalidSinkResponse { .. }));
        assert_eq!(held.held(), &[MouseButton::Left, MouseButton::Middle]);
    }

    #[test]
    fn held_mouse_cleanup_reverse_order_failure_and_retry() {
        let mut held = HeldMouseButtons::new();
        let mut sink = ScriptedMouseSink::new();
        held.dispatch(
            &mut sink,
            &[
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonDown(MouseButton::Middle),
            ],
        )
        .unwrap();

        // Reverse order is Middle, then Left. Fail Middle, succeed Left.
        sink.push(Err(DispatchError::Failed {
            detail: "blocked".to_string(),
        }))
        .push(Ok(()));

        let err = held.release_all(&mut sink).unwrap_err();
        assert_eq!(err.released, vec![MouseButton::Left]);
        assert_eq!(err.failures.len(), 1);
        assert_eq!(err.failures[0].button, MouseButton::Middle);
        assert_eq!(err.remaining, vec![MouseButton::Middle]);
        assert_eq!(held.held(), &[MouseButton::Middle]);

        // Retry releases remaining Middle button.
        let report = held.release_all(&mut sink).unwrap();
        assert_eq!(report.released, vec![MouseButton::Middle]);
        assert!(held.is_empty());

        // Second empty cleanup is a no-op.
        let calls = sink.calls;
        assert!(held.release_all(&mut sink).unwrap().released.is_empty());
        assert_eq!(sink.calls, calls);
    }
}
