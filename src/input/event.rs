#![forbid(unsafe_code)]
//! Typed keyboard input events and deterministic chord expansion.
//!
//! Events identify inputs by typed value ([`Key`] / [`Modifier`]), never by display
//! label and never by a Windows virtual-key code. Left/right modifier identity and the
//! numpad/top-row distinction are preserved. Expansion only orders events; *when* they
//! are dispatched (hold durations, delays) is decided by the scheduler.

use std::fmt;

use super::key::{Key, KeyChord, Modifier};

/// One physical-key-like input: an ordinary key or a modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyboardInput {
    Key(Key),
    Modifier(Modifier),
}

impl From<Key> for KeyboardInput {
    fn from(key: Key) -> Self {
        KeyboardInput::Key(key)
    }
}

impl From<Modifier> for KeyboardInput {
    fn from(modifier: Modifier) -> Self {
        KeyboardInput::Modifier(modifier)
    }
}

impl fmt::Display for KeyboardInput {
    /// Presentation only; never used as an identifier.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyboardInput::Key(k) => f.write_str(k.label()),
            KeyboardInput::Modifier(m) => f.write_str(m.label()),
        }
    }
}

/// A single key transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputEvent {
    KeyDown(KeyboardInput),
    KeyUp(KeyboardInput),
}

impl InputEvent {
    /// The input this event acts on.
    pub const fn input(self) -> KeyboardInput {
        match self {
            InputEvent::KeyDown(i) | InputEvent::KeyUp(i) => i,
        }
    }

    pub const fn is_down(self) -> bool {
        matches!(self, InputEvent::KeyDown(_))
    }
}

impl fmt::Display for InputEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputEvent::KeyDown(i) => write!(f, "{i} down"),
            InputEvent::KeyUp(i) => write!(f, "{i} up"),
        }
    }
}

/// Inputs of a chord in press order: modifiers in canonical order, then the primary key.
/// A standalone modifier yields just that modifier.
pub fn press_inputs(chord: KeyChord) -> Vec<KeyboardInput> {
    if let Some(m) = chord.standalone_modifier() {
        return vec![KeyboardInput::Modifier(m)];
    }
    let mut inputs: Vec<KeyboardInput> = chord
        .modifiers()
        .iter()
        .map(KeyboardInput::Modifier)
        .collect();
    inputs.extend(chord.primary_key().map(KeyboardInput::Key));
    inputs
}

/// Key-down events for a chord, in press order.
pub fn press_events(chord: KeyChord) -> Vec<InputEvent> {
    press_inputs(chord)
        .into_iter()
        .map(InputEvent::KeyDown)
        .collect()
}

/// Key-up events for a chord: the exact reverse of press order (primary key first).
pub fn release_events(chord: KeyChord) -> Vec<InputEvent> {
    press_inputs(chord)
        .into_iter()
        .rev()
        .map(InputEvent::KeyUp)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputEvent::{KeyDown, KeyUp};

    fn k(key: Key) -> KeyboardInput {
        KeyboardInput::Key(key)
    }
    fn m(modifier: Modifier) -> KeyboardInput {
        KeyboardInput::Modifier(modifier)
    }

    #[test]
    fn single_key_press_and_release() {
        let c = KeyChord::key(Key::Space);
        assert_eq!(press_events(c), vec![KeyDown(k(Key::Space))]);
        assert_eq!(release_events(c), vec![KeyUp(k(Key::Space))]);
    }

    #[test]
    fn standalone_modifier_press_and_release() {
        let c = KeyChord::modifier(Modifier::LeftShift);
        assert_eq!(press_events(c), vec![KeyDown(m(Modifier::LeftShift))]);
        assert_eq!(release_events(c), vec![KeyUp(m(Modifier::LeftShift))]);
    }

    #[test]
    fn chord_press_order_and_reverse_release() {
        let c = KeyChord::new(&[Modifier::LeftShift, Modifier::LeftCtrl], Key::S).unwrap();
        assert_eq!(
            press_events(c),
            vec![
                KeyDown(m(Modifier::LeftCtrl)),
                KeyDown(m(Modifier::LeftShift)),
                KeyDown(k(Key::S)),
            ]
        );
        assert_eq!(
            release_events(c),
            vec![
                KeyUp(k(Key::S)),
                KeyUp(m(Modifier::LeftShift)),
                KeyUp(m(Modifier::LeftCtrl)),
            ]
        );
    }

    #[test]
    fn left_right_identity_is_preserved() {
        let c = KeyChord::new(&[Modifier::RightCtrl, Modifier::LeftAlt], Key::Delete).unwrap();
        assert_eq!(
            press_inputs(c),
            vec![m(Modifier::RightCtrl), m(Modifier::LeftAlt), k(Key::Delete)]
        );
        assert_ne!(m(Modifier::LeftCtrl), m(Modifier::RightCtrl));
    }

    #[test]
    fn numpad_and_top_row_are_distinct_inputs() {
        assert_ne!(k(Key::Numpad0), k(Key::Digit0));
        assert_ne!(k(Key::NumpadEnter), k(Key::Enter));
        assert_eq!(
            press_events(KeyChord::key(Key::Numpad0)),
            vec![KeyDown(k(Key::Numpad0))]
        );
    }

    #[test]
    fn event_accessors_and_labels() {
        let e = KeyDown(m(Modifier::RightWin));
        assert!(e.is_down());
        assert_eq!(e.input(), m(Modifier::RightWin));
        assert!(!KeyUp(k(Key::A)).is_down());
        assert_eq!(e.to_string(), "Right Win down");
    }
}
