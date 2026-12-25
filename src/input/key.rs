//! Platform-independent keyboard keys, modifiers and chords.
//!
//! # Terminology
//! - A **keyboard key** ([`Key`], [`Modifier`]) is a logical key of a standard
//!   104/105-key keyboard, such as "Space" or "Numpad 0". This is what Otto stores.
//! - A **physical key location** is where that key sits on a particular keyboard
//!   (scan code). Not modeled here.
//! - A **Windows virtual-key code** (`VK_*`) is a Win32 representation. It is
//!   deliberately absent from this module; the future Win32 backend (P1-4) alone
//!   translates this model into `SendInput` structures and decides how layouts,
//!   scan codes and extended-key flags apply.
//! - A **Unicode character** is text. This model describes key *operations*, not text
//!   insertion; punctuation keys are named after their US-layout role, and the
//!   character they produce depends on the active keyboard layout.
//!
//! # Platform restrictions (not validated here)
//! Valid operating-system shortcuts such as Ctrl+Alt+Delete, Win+L or Alt+Tab are
//! representable. Windows may reserve, intercept or ignore synthetic input for some of
//! them (secure attention sequence, elevated windows, secure desktop). That is a
//! dispatch-time concern, not a validation error.

use std::fmt;
use std::time::Duration;

macro_rules! keys {
    ($($variant:ident => $label:literal),+ $(,)?) => {
        /// A non-modifier keyboard key.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Key {
            $(
                #[doc = $label]
                $variant,
            )+
        }

        impl Key {
            /// Every supported key, in declaration order.
            pub const ALL: &'static [Key] = &[$(Key::$variant),+];

            /// Human-readable label, e.g. `"Page Up"`.
            pub const fn label(self) -> &'static str {
                match self {
                    $(Key::$variant => $label),+
                }
            }
        }
    };
}

keys! {
    // Letters
    A => "A", B => "B", C => "C", D => "D", E => "E", F => "F", G => "G", H => "H",
    I => "I", J => "J", K => "K", L => "L", M => "M", N => "N", O => "O", P => "P",
    Q => "Q", R => "R", S => "S", T => "T", U => "U", V => "V", W => "W", X => "X",
    Y => "Y", Z => "Z",
    // Top-row digits
    Digit0 => "0", Digit1 => "1", Digit2 => "2", Digit3 => "3", Digit4 => "4",
    Digit5 => "5", Digit6 => "6", Digit7 => "7", Digit8 => "8", Digit9 => "9",
    // Function keys
    F1 => "F1", F2 => "F2", F3 => "F3", F4 => "F4", F5 => "F5", F6 => "F6",
    F7 => "F7", F8 => "F8", F9 => "F9", F10 => "F10", F11 => "F11", F12 => "F12",
    F13 => "F13", F14 => "F14", F15 => "F15", F16 => "F16", F17 => "F17", F18 => "F18",
    F19 => "F19", F20 => "F20", F21 => "F21", F22 => "F22", F23 => "F23", F24 => "F24",
    // Navigation and editing
    ArrowUp => "Up Arrow", ArrowDown => "Down Arrow",
    ArrowLeft => "Left Arrow", ArrowRight => "Right Arrow",
    Home => "Home", End => "End", PageUp => "Page Up", PageDown => "Page Down",
    Insert => "Insert", Delete => "Delete",
    Backspace => "Backspace", Enter => "Enter", Tab => "Tab", Escape => "Escape",
    Space => "Space",
    // System and lock keys
    PrintScreen => "Print Screen", ScrollLock => "Scroll Lock", PauseBreak => "Pause/Break",
    CapsLock => "Caps Lock", NumLock => "Num Lock",
    // Numpad
    Numpad0 => "Numpad 0", Numpad1 => "Numpad 1", Numpad2 => "Numpad 2",
    Numpad3 => "Numpad 3", Numpad4 => "Numpad 4", Numpad5 => "Numpad 5",
    Numpad6 => "Numpad 6", Numpad7 => "Numpad 7", Numpad8 => "Numpad 8",
    Numpad9 => "Numpad 9",
    NumpadAdd => "Numpad +", NumpadSubtract => "Numpad -",
    NumpadMultiply => "Numpad *", NumpadDivide => "Numpad /",
    NumpadDecimal => "Numpad .", NumpadEnter => "Numpad Enter",
    // Punctuation / OEM keys, named by their US-layout role
    Semicolon => "Semicolon", Equals => "Equals", Comma => "Comma", Minus => "Minus",
    Period => "Period", Slash => "Slash", Backquote => "Backquote",
    LeftBracket => "Left Bracket", Backslash => "Backslash",
    RightBracket => "Right Bracket", Quote => "Quote",
    // Multimedia keys
    VolumeMute => "Volume Mute", VolumeDown => "Volume Down", VolumeUp => "Volume Up",
    MediaNext => "Media Next", MediaPrev => "Media Prev", MediaPlayPause => "Media Play/Pause",
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A modifier key, with its left/right side.
///
/// Declaration order is the canonical order used for labels and iteration:
/// Ctrl, Shift, Alt, Win (left before right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Modifier {
    LeftCtrl,
    RightCtrl,
    LeftShift,
    RightShift,
    LeftAlt,
    RightAlt,
    LeftWin,
    RightWin,
}

impl Modifier {
    /// All modifiers in canonical order.
    pub const ALL: [Modifier; 8] = [
        Modifier::LeftCtrl,
        Modifier::RightCtrl,
        Modifier::LeftShift,
        Modifier::RightShift,
        Modifier::LeftAlt,
        Modifier::RightAlt,
        Modifier::LeftWin,
        Modifier::RightWin,
    ];

    /// Full label including the side, e.g. `"Left Ctrl"`. Used for standalone presses.
    pub const fn label(self) -> &'static str {
        match self {
            Modifier::LeftCtrl => "Left Ctrl",
            Modifier::RightCtrl => "Right Ctrl",
            Modifier::LeftShift => "Left Shift",
            Modifier::RightShift => "Right Shift",
            Modifier::LeftAlt => "Left Alt",
            Modifier::RightAlt => "Right Alt",
            Modifier::LeftWin => "Left Win",
            Modifier::RightWin => "Right Win",
        }
    }

    /// Label used inside a chord: the left key is the default and drops its side
    /// (`"Ctrl"`), the right key keeps it (`"Right Ctrl"`).
    const fn chord_label(self) -> &'static str {
        match self {
            Modifier::LeftCtrl => "Ctrl",
            Modifier::LeftShift => "Shift",
            Modifier::LeftAlt => "Alt",
            Modifier::LeftWin => "Win",
            other => other.label(),
        }
    }

    const fn is_left(self) -> bool {
        matches!(
            self,
            Modifier::LeftCtrl | Modifier::LeftShift | Modifier::LeftAlt | Modifier::LeftWin
        )
    }

    /// The same modifier on the other side of the keyboard.
    const fn opposite(self) -> Modifier {
        match self {
            Modifier::LeftCtrl => Modifier::RightCtrl,
            Modifier::RightCtrl => Modifier::LeftCtrl,
            Modifier::LeftShift => Modifier::RightShift,
            Modifier::RightShift => Modifier::LeftShift,
            Modifier::LeftAlt => Modifier::RightAlt,
            Modifier::RightAlt => Modifier::LeftAlt,
            Modifier::LeftWin => Modifier::RightWin,
            Modifier::RightWin => Modifier::LeftWin,
        }
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

impl fmt::Display for Modifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A validated set of modifiers: no duplicates, and never both sides of one modifier.
///
/// The inner bit set is private, so an invalid set cannot be constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    /// The empty set.
    pub const NONE: Modifiers = Modifiers(0);

    /// Builds a set from a list, rejecting duplicates and left+right conflicts.
    pub fn try_from_slice(list: &[Modifier]) -> Result<Modifiers, KeyValidationError> {
        let mut set = Modifiers::NONE;
        for &m in list {
            if set.contains(m) {
                return Err(KeyValidationError::DuplicateModifier(m));
            }
            if set.contains(m.opposite()) {
                let (left, right) = if m.is_left() {
                    (m, m.opposite())
                } else {
                    (m.opposite(), m)
                };
                return Err(KeyValidationError::ConflictingModifierSides { left, right });
            }
            set.0 |= m.bit();
        }
        Ok(set)
    }

    pub const fn contains(self, m: Modifier) -> bool {
        self.0 & m.bit() != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Members in canonical order (Ctrl, Shift, Alt, Win).
    pub fn iter(self) -> impl Iterator<Item = Modifier> {
        Modifier::ALL.into_iter().filter(move |m| self.contains(*m))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Repr {
    /// A modifier pressed on its own, e.g. "Left Shift".
    Standalone(Modifier),
    /// Zero or more modifiers plus exactly one primary key.
    Combo { modifiers: Modifiers, key: Key },
}

/// A keyboard operation target: either one key with optional modifiers, or one
/// modifier pressed alone.
///
/// The two cases are distinct, so a standalone modifier can never be confused with an
/// "incomplete" chord, and a chord without a primary key is unrepresentable
/// (`Ctrl+Shift` alone must be expressed as two actions or is unsupported).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord(Repr);

impl KeyChord {
    /// A single ordinary key, e.g. `Space` or `F5`.
    pub const fn key(key: Key) -> KeyChord {
        KeyChord(Repr::Combo {
            modifiers: Modifiers::NONE,
            key,
        })
    }

    /// A modifier pressed on its own, e.g. `Left Shift`.
    pub const fn modifier(modifier: Modifier) -> KeyChord {
        KeyChord(Repr::Standalone(modifier))
    }

    /// A key combined with modifiers, e.g. `Ctrl+Shift+S`. An empty list is the same as
    /// [`KeyChord::key`].
    pub fn new(modifiers: &[Modifier], key: Key) -> Result<KeyChord, KeyValidationError> {
        Ok(KeyChord(Repr::Combo {
            modifiers: Modifiers::try_from_slice(modifiers)?,
            key,
        }))
    }

    /// Modifiers held while the primary key is pressed. Empty for a standalone modifier.
    pub const fn modifiers(&self) -> Modifiers {
        match self.0 {
            Repr::Standalone(_) => Modifiers::NONE,
            Repr::Combo { modifiers, .. } => modifiers,
        }
    }

    /// The primary key, or `None` for a standalone modifier.
    pub const fn primary_key(&self) -> Option<Key> {
        match self.0 {
            Repr::Standalone(_) => None,
            Repr::Combo { key, .. } => Some(key),
        }
    }

    /// The modifier for a standalone press, or `None` for a key or combination.
    pub const fn standalone_modifier(&self) -> Option<Modifier> {
        match self.0 {
            Repr::Standalone(m) => Some(m),
            Repr::Combo { .. } => None,
        }
    }
}

impl fmt::Display for KeyChord {
    /// `Space`, `Ctrl+Shift+S`, `Right Ctrl+C`, `Left Shift`. Modifier order is fixed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Repr::Standalone(m) => f.write_str(m.label()),
            Repr::Combo { modifiers, key } => {
                for m in modifiers.iter() {
                    write!(f, "{}+", m.chord_label())?;
                }
                f.write_str(key.label())
            }
        }
    }
}

/// Structured validation failure for keyboard input. Each variant carries the data a UI
/// needs to point at the problem; [`fmt::Display`] gives a plain-language message.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyValidationError {
    /// The same modifier was listed twice.
    DuplicateModifier(Modifier),
    /// Both the left and right version of one modifier were listed.
    ConflictingModifierSides { left: Modifier, right: Modifier },
    /// The hold duration exceeds [`crate::input::keyboard::MAX_HOLD`].
    HoldTooLong { requested: Duration, max: Duration },
    /// The hold duration was negative, not a number, infinite or too large to represent.
    HoldNotRepresentable { seconds: f64 },
}

impl fmt::Display for KeyValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyValidationError::DuplicateModifier(m) => write!(
                f,
                "{m} is listed more than once. Use each modifier only once."
            ),
            KeyValidationError::ConflictingModifierSides { left, right } => {
                write!(f, "{left} and {right} cannot be combined. Choose one side.")
            }
            KeyValidationError::HoldTooLong { requested, max } => write!(
                f,
                "The hold time {requested:?} is longer than the maximum of {max:?}."
            ),
            KeyValidationError::HoldNotRepresentable { seconds } => write!(
                f,
                "The hold time {seconds} seconds is not valid. Enter a finite number of seconds that is zero or more."
            ),
        }
    }
}

impl std::error::Error for KeyValidationError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn category_representatives_and_labels() {
        assert_eq!(Key::A.label(), "A");
        assert_eq!(Key::Z.label(), "Z");
        assert_eq!(Key::Digit0.label(), "0");
        assert_eq!(Key::Digit9.label(), "9");
        assert_eq!(Key::ArrowLeft.label(), "Left Arrow");
        assert_eq!(Key::PageUp.label(), "Page Up");
        assert_eq!(Key::Home.label(), "Home");
        assert_eq!(Key::Delete.label(), "Delete");
        assert_eq!(Key::Space.label(), "Space");
        assert_eq!(Key::PrintScreen.label(), "Print Screen");
        assert_eq!(Key::PauseBreak.label(), "Pause/Break");
        assert_eq!(Key::CapsLock.label(), "Caps Lock");
        assert_eq!(Key::Semicolon.label(), "Semicolon");
        assert_eq!(Key::Quote.to_string(), "Quote");
    }

    #[test]
    fn function_key_boundaries() {
        assert_eq!(Key::F1.label(), "F1");
        assert_eq!(Key::F12.label(), "F12");
        assert_eq!(Key::F13.label(), "F13");
        assert_eq!(Key::F24.label(), "F24");
        let f_keys = Key::ALL
            .iter()
            .filter(|k| {
                k.label().starts_with('F')
                    && k.label().len() > 1
                    && k.label()[1..].chars().all(|c| c.is_ascii_digit())
            })
            .count();
        assert_eq!(f_keys, 24);
    }

    #[test]
    fn numpad_is_distinct_from_top_row() {
        assert_ne!(Key::Numpad0, Key::Digit0);
        assert_eq!(Key::Numpad0.label(), "Numpad 0");
        assert_ne!(Key::NumpadEnter, Key::Enter);
        assert_eq!(Key::NumpadAdd.label(), "Numpad +");
        assert_eq!(Key::NumpadDivide.label(), "Numpad /");
    }

    #[test]
    fn all_keys_are_unique_with_unique_labels() {
        let labels: HashSet<_> = Key::ALL.iter().map(|k| k.label()).collect();
        assert_eq!(labels.len(), Key::ALL.len());
        let keys: HashSet<_> = Key::ALL.iter().collect();
        assert_eq!(keys.len(), Key::ALL.len());
        // letters + digits + F-keys + nav/editing + system/lock + numpad + punctuation + multimedia
        assert_eq!(Key::ALL.len(), 26 + 10 + 24 + 15 + 5 + 16 + 11 + 6);
    }

    #[test]
    fn modifiers_keep_left_right_distinct() {
        assert_ne!(Modifier::LeftCtrl, Modifier::RightCtrl);
        assert_eq!(Modifier::LeftCtrl.label(), "Left Ctrl");
        assert_eq!(Modifier::RightWin.label(), "Right Win");
        assert_eq!(Modifier::ALL.len(), 8);
        let bits: HashSet<_> = Modifier::ALL.iter().map(|m| m.bit()).collect();
        assert_eq!(bits.len(), 8);
    }

    #[test]
    fn single_key_chord() {
        let c = KeyChord::key(Key::Space);
        assert_eq!(c.to_string(), "Space");
        assert_eq!(c.primary_key(), Some(Key::Space));
        assert!(c.modifiers().is_empty());
        assert_eq!(c.standalone_modifier(), None);
        assert_eq!(KeyChord::new(&[], Key::Space).unwrap(), c);
    }

    #[test]
    fn multi_modifier_chords_and_labels() {
        let c = KeyChord::new(&[Modifier::LeftCtrl], Key::C).unwrap();
        assert_eq!(c.to_string(), "Ctrl+C");
        let c = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
        assert_eq!(c.to_string(), "Ctrl+Shift+S");
        assert_eq!(c.modifiers().len(), 2);
        let c = KeyChord::new(&[Modifier::LeftAlt], Key::Tab).unwrap();
        assert_eq!(c.to_string(), "Alt+Tab");
        let c = KeyChord::new(&[Modifier::RightCtrl, Modifier::LeftWin], Key::Numpad0).unwrap();
        assert_eq!(c.to_string(), "Right Ctrl+Win+Numpad 0");
    }

    #[test]
    fn modifier_order_is_deterministic() {
        let a = KeyChord::new(
            &[
                Modifier::LeftWin,
                Modifier::LeftAlt,
                Modifier::LeftShift,
                Modifier::LeftCtrl,
            ],
            Key::F5,
        )
        .unwrap();
        let b = KeyChord::new(
            &[
                Modifier::LeftCtrl,
                Modifier::LeftShift,
                Modifier::LeftAlt,
                Modifier::LeftWin,
            ],
            Key::F5,
        )
        .unwrap();
        assert_eq!(a, b);
        assert_eq!(a.to_string(), "Ctrl+Shift+Alt+Win+F5");
        assert_eq!(a.to_string(), b.to_string());
    }

    #[test]
    fn standalone_modifier_is_not_a_chord() {
        let c = KeyChord::modifier(Modifier::LeftShift);
        assert_eq!(c.to_string(), "Left Shift");
        assert_eq!(c.standalone_modifier(), Some(Modifier::LeftShift));
        assert_eq!(c.primary_key(), None);
        assert!(c.modifiers().is_empty());
        assert_ne!(c, KeyChord::new(&[Modifier::LeftShift], Key::A).unwrap());
    }

    #[test]
    fn duplicate_modifiers_rejected() {
        let err = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftCtrl], Key::C).unwrap_err();
        assert_eq!(
            err,
            KeyValidationError::DuplicateModifier(Modifier::LeftCtrl)
        );
        assert!(err.to_string().contains("Left Ctrl"));
    }

    #[test]
    fn left_and_right_of_same_modifier_rejected() {
        let err = KeyChord::new(&[Modifier::RightShift, Modifier::LeftShift], Key::A).unwrap_err();
        assert_eq!(
            err,
            KeyValidationError::ConflictingModifierSides {
                left: Modifier::LeftShift,
                right: Modifier::RightShift
            }
        );
        assert!(err.to_string().contains("Choose one side"));
    }

    #[test]
    fn different_modifiers_on_different_sides_are_allowed() {
        assert!(KeyChord::new(&[Modifier::LeftCtrl, Modifier::RightAlt], Key::Delete).is_ok());
    }

    #[test]
    fn os_special_shortcuts_are_representable() {
        assert!(KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftAlt], Key::Delete).is_ok());
        assert!(KeyChord::new(&[Modifier::LeftWin], Key::L).is_ok());
    }

    // Not testable through the public API (unrepresentable by construction): a chord
    // with no primary key and several modifiers, or a `Modifiers` set holding both
    // sides of one modifier. Fields are private and every constructor validates.
}
