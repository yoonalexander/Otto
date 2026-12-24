//! The keyboard input operation: *what* to press and for how long.
//!
//! This is a low-level input description only. Repeat intervals, repeat counts,
//! sequence delays, calendar schedules and automation lifecycle state belong to the
//! automation and scheduler layers and are intentionally not part of this type.

use std::fmt;
use std::time::Duration;

use super::key::{KeyChord, KeyValidationError};

/// Longest accepted hold time.
///
/// Purpose: bound how long a key can stay logically down because of a typo or unit
/// mistake (for example minutes entered as milliseconds), which limits the stuck-key
/// exposure described in ARCHITECTURE.md §5. One hour is far above realistic use
/// ("hold W for 3 seconds"); it is a safety bound, not a technical limit.
pub const MAX_HOLD: Duration = Duration::from_secs(60 * 60);

/// A validated keyboard operation.
///
/// A zero hold duration is an ordinary press-and-release, not an error. Fields are
/// private so a value with an out-of-range hold cannot exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyboardAction {
    chord: KeyChord,
    hold: Duration,
}

impl KeyboardAction {
    /// An ordinary press and release (zero hold).
    pub const fn press(chord: KeyChord) -> KeyboardAction {
        KeyboardAction {
            chord,
            hold: Duration::ZERO,
        }
    }

    /// Press, keep held for `hold`, then release. `Duration::ZERO` equals [`press`].
    ///
    /// [`press`]: KeyboardAction::press
    pub fn with_hold(
        chord: KeyChord,
        hold: Duration,
    ) -> Result<KeyboardAction, KeyValidationError> {
        if hold > MAX_HOLD {
            return Err(KeyValidationError::HoldTooLong {
                requested: hold,
                max: MAX_HOLD,
            });
        }
        Ok(KeyboardAction { chord, hold })
    }

    /// Like [`with_hold`](KeyboardAction::with_hold) for user-entered fractional
    /// seconds. Negative, NaN, infinite or unrepresentably large values are rejected
    /// without panicking.
    pub fn with_hold_secs_f64(
        chord: KeyChord,
        seconds: f64,
    ) -> Result<KeyboardAction, KeyValidationError> {
        let hold = Duration::try_from_secs_f64(seconds)
            .map_err(|_| KeyValidationError::HoldNotRepresentable { seconds })?;
        KeyboardAction::with_hold(chord, hold)
    }

    pub const fn chord(&self) -> KeyChord {
        self.chord
    }

    pub const fn hold(&self) -> Duration {
        self.hold
    }
}

impl fmt::Display for KeyboardAction {
    /// `Space`, or `W (hold 3s)` when a hold is set.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.hold.is_zero() {
            write!(f, "{}", self.chord)
        } else {
            write!(f, "{} (hold {:?})", self.chord, self.hold)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::key::{Key, Modifier};

    fn space() -> KeyChord {
        KeyChord::key(Key::Space)
    }

    #[test]
    fn ordinary_press_has_zero_hold() {
        let a = KeyboardAction::press(space());
        assert_eq!(a.hold(), Duration::ZERO);
        assert_eq!(a.chord(), space());
        assert_eq!(a.to_string(), "Space");
        assert_eq!(
            KeyboardAction::with_hold(space(), Duration::ZERO).unwrap(),
            a
        );
    }

    #[test]
    fn valid_nonzero_hold() {
        let w = KeyChord::key(Key::W);
        let a = KeyboardAction::with_hold(w, Duration::from_secs(3)).unwrap();
        assert_eq!(a.hold(), Duration::from_secs(3));
        assert_eq!(a.to_string(), "W (hold 3s)");
        let a = KeyboardAction::with_hold(w, Duration::from_millis(1)).unwrap();
        assert_eq!(a.hold(), Duration::from_millis(1));
    }

    #[test]
    fn hold_boundary() {
        assert!(KeyboardAction::with_hold(space(), MAX_HOLD).is_ok());
        let over = MAX_HOLD + Duration::from_nanos(1);
        let err = KeyboardAction::with_hold(space(), over).unwrap_err();
        assert_eq!(
            err,
            KeyValidationError::HoldTooLong {
                requested: over,
                max: MAX_HOLD
            }
        );
        assert!(err.to_string().contains("longer than the maximum"));
    }

    #[test]
    fn extreme_duration_does_not_panic() {
        let err = KeyboardAction::with_hold(space(), Duration::MAX).unwrap_err();
        assert!(matches!(err, KeyValidationError::HoldTooLong { .. }));
    }

    #[test]
    fn fractional_seconds_conversion() {
        let a = KeyboardAction::with_hold_secs_f64(space(), 0.5).unwrap();
        assert_eq!(a.hold(), Duration::from_millis(500));
        assert_eq!(
            KeyboardAction::with_hold_secs_f64(space(), 0.0)
                .unwrap()
                .hold(),
            Duration::ZERO
        );
    }

    #[test]
    fn invalid_seconds_are_rejected_without_panic() {
        for bad in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            let err = KeyboardAction::with_hold_secs_f64(space(), bad).unwrap_err();
            assert!(
                matches!(err, KeyValidationError::HoldNotRepresentable { .. }),
                "{bad}"
            );
            assert!(!err.to_string().is_empty());
        }
        // Representable but over the limit is a different, structured error.
        let err = KeyboardAction::with_hold_secs_f64(space(), 7200.0).unwrap_err();
        assert!(matches!(err, KeyValidationError::HoldTooLong { .. }));
    }

    #[test]
    fn standalone_modifier_action() {
        let a = KeyboardAction::press(KeyChord::modifier(Modifier::LeftShift));
        assert_eq!(a.to_string(), "Left Shift");
        let a = KeyboardAction::with_hold(
            KeyChord::modifier(Modifier::LeftCtrl),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(a.to_string(), "Left Ctrl (hold 1s)");
    }

    #[test]
    fn chord_action_label() {
        let c = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
        assert_eq!(KeyboardAction::press(c).to_string(), "Ctrl+Shift+S");
    }
}
