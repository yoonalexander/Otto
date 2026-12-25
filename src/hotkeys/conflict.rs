#![forbid(unsafe_code)]
//! Pure hotkey conflict validation and fail-safe runtime dispatch guard.
//!
//! Implements the conservative hook-free strategy in `docs/ARCHITECTURE.md` §6:
//! - Control hotkeys (`Toggle`, `EmergencyStop`) use Win32 `RegisterHotKey` semantics:
//!   side-independent modifiers (`Ctrl`, `Alt`, `Shift`, `Win`) plus a primary key.
//! - Static validation checks control-binding uniqueness and evaluates each action's
//!   effective chord (its own modifiers plus modifiers held by any other nonzero-hold
//!   action).
//! - [`RuntimeHotkeyGuard::check_dispatch`] fails safe by refusing any automation
//!   dispatch whose effective chord matches a registered control hotkey. It **never**
//!   filters, delays, or suppresses incoming emergency-stop events.

use std::fmt;

use crate::input::event::KeyboardInput;
use crate::input::key::{Key, KeyChord, Modifier, Modifiers};
use crate::input::keyboard::KeyboardAction;

/// Role of a system-wide Otto control hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlHotkeyRole {
    /// Start or pause automation (default `F8`).
    Toggle,
    /// Immediate emergency stop (default `F9`).
    EmergencyStop,
}

impl ControlHotkeyRole {
    pub const fn label(self) -> &'static str {
        match self {
            ControlHotkeyRole::Toggle => "Start/Pause",
            ControlHotkeyRole::EmergencyStop => "Emergency Stop",
        }
    }
}

impl fmt::Display for ControlHotkeyRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Side-independent modifier flags matching Win32 `RegisterHotKey` semantics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct HotkeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl HotkeyModifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
    };

    pub const fn is_empty(self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.win
    }

    /// Returns `true` when every modifier set in `other` is also set in `self`.
    pub const fn is_superset_of(self, other: Self) -> bool {
        (!other.ctrl || self.ctrl)
            && (!other.alt || self.alt)
            && (!other.shift || self.shift)
            && (!other.win || self.win)
    }

    /// Collapses a left/right [`Modifier`] into its side-independent flag.
    pub fn insert_modifier(&mut self, modifier: Modifier) {
        match modifier {
            Modifier::LeftCtrl | Modifier::RightCtrl => self.ctrl = true,
            Modifier::LeftAlt | Modifier::RightAlt => self.alt = true,
            Modifier::LeftShift | Modifier::RightShift => self.shift = true,
            Modifier::LeftWin | Modifier::RightWin => self.win = true,
        }
    }

    pub fn from_modifiers(mods: &Modifiers) -> Self {
        let mut out = Self::NONE;
        for m in mods.iter() {
            out.insert_modifier(m);
        }
        out
    }
}

impl fmt::Display for HotkeyModifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let mut write_one = |name: &str| -> fmt::Result {
            if !first {
                f.write_str("+")?;
            }
            first = false;
            f.write_str(name)
        };
        if self.ctrl {
            write_one("Ctrl")?;
        }
        if self.alt {
            write_one("Alt")?;
        }
        if self.shift {
            write_one("Shift")?;
        }
        if self.win {
            write_one("Win")?;
        }
        Ok(())
    }
}

/// A registered control hotkey binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeyBinding {
    pub role: ControlHotkeyRole,
    pub key: Key,
    pub modifiers: HotkeyModifiers,
}

impl HotkeyBinding {
    /// Default Otto control hotkeys: `F8` (Start/Pause) and `F9` (Emergency Stop).
    pub fn default_bindings() -> Vec<Self> {
        vec![
            Self {
                role: ControlHotkeyRole::Toggle,
                key: Key::F8,
                modifiers: HotkeyModifiers::NONE,
            },
            Self {
                role: ControlHotkeyRole::EmergencyStop,
                key: Key::F9,
                modifiers: HotkeyModifiers::NONE,
            },
        ]
    }

    /// Converts a [`KeyChord`] into a control hotkey binding.
    ///
    /// Returns `None` for a standalone modifier chord because `RegisterHotKey` requires
    /// a primary key.
    pub fn from_chord(role: ControlHotkeyRole, chord: KeyChord) -> Option<Self> {
        let key = chord.primary_key()?;
        let modifiers = HotkeyModifiers::from_modifiers(&chord.modifiers());
        Some(Self {
            role,
            key,
            modifiers,
        })
    }

    /// Conservative match check:
    /// - A bare-key hotkey matches any chord with the same key regardless of modifiers.
    /// - A modified hotkey matches when `key` equals `self.key` and `effective_mods` is
    ///   a superset of `self.modifiers`.
    pub const fn matches(self, key: Key, effective_mods: HotkeyModifiers) -> bool {
        if key as u16 != self.key as u16 {
            return false;
        }
        if self.modifiers.is_empty() {
            true
        } else {
            effective_mods.is_superset_of(self.modifiers)
        }
    }
}

impl fmt::Display for HotkeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.is_empty() {
            write!(f, "{}", self.key)
        } else {
            write!(f, "{}+{}", self.modifiers, self.key)
        }
    }
}

/// Computes the side-independent modifier set combining an action's own modifiers with
/// any modifiers that may currently be held.
pub fn effective_modifiers(action_mods: &Modifiers, possibly_held: &[Modifier]) -> HotkeyModifiers {
    let mut out = HotkeyModifiers::from_modifiers(action_mods);
    for &m in possibly_held {
        out.insert_modifier(m);
    }
    out
}

/// Structured conflict reported by static validation or the runtime guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyConflict {
    /// Two control hotkeys resolve to the same side-independent key+modifier binding.
    DuplicateControlBindings {
        first: HotkeyBinding,
        second: HotkeyBinding,
    },
    /// An automation action's effective chord could trigger a registered control hotkey.
    ActionConflictsWithHotkey {
        action_index: usize,
        action_chord: KeyChord,
        hotkey: HotkeyBinding,
        held_context: HotkeyModifiers,
    },
}

impl fmt::Display for HotkeyConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyConflict::DuplicateControlBindings { first, second } => write!(
                f,
                "{} and {} are both bound to {first}. Choose unique shortcuts.",
                first.role, second.role
            ),
            HotkeyConflict::ActionConflictsWithHotkey {
                action_index,
                action_chord,
                hotkey,
                held_context,
            } => {
                let n = action_index + 1;
                if held_context.is_empty() {
                    write!(
                        f,
                        "Action {n} presses {action_chord}, which matches Otto's {} ({hotkey}). \
                         Change the action key or the {} shortcut.",
                        hotkey.role, hotkey.role
                    )
                } else {
                    write!(
                        f,
                        "Action {n} presses {action_chord} (effective modifiers: {held_context}), \
                         which can trigger Otto's {} ({hotkey}). Change the action key or the {} shortcut.",
                        hotkey.role, hotkey.role
                    )
                }
            }
        }
    }
}

impl std::error::Error for HotkeyConflict {}

/// Validates that all control hotkey bindings are unique (ignoring left/right modifier sides).
pub fn validate_hotkey_bindings(bindings: &[HotkeyBinding]) -> Vec<HotkeyConflict> {
    let mut conflicts = Vec::new();
    for i in 0..bindings.len() {
        for j in (i + 1)..bindings.len() {
            let a = bindings[i];
            let b = bindings[j];
            if a.key == b.key && a.modifiers == b.modifiers {
                conflicts.push(HotkeyConflict::DuplicateControlBindings {
                    first: a,
                    second: b,
                });
            }
        }
    }
    conflicts
}

/// Validates every action against registered control hotkeys using conservative
/// cross-action overlap analysis: any modifier held by another action with a nonzero
/// hold duration is assumed possibly down when evaluating `actions[i]`.
pub fn validate_actions_against_hotkeys(
    actions: &[KeyboardAction],
    bindings: &[HotkeyBinding],
) -> Vec<HotkeyConflict> {
    let mut conflicts = Vec::new();

    for (i, action) in actions.iter().enumerate() {
        let chord = action.chord();
        let Some(primary_key) = chord.primary_key() else {
            // Standalone modifier cannot trigger a primary-key hotkey directly; it only
            // contributes to `possibly_held` for other actions when `hold > 0`.
            continue;
        };

        let mut possibly_held = Vec::new();
        for (j, other) in actions.iter().enumerate() {
            if i == j || other.hold().is_zero() {
                continue;
            }
            let other_chord = other.chord();
            if let Some(m) = other_chord.standalone_modifier() {
                possibly_held.push(m);
            } else {
                possibly_held.extend(other_chord.modifiers().iter());
            }
        }

        let eff = effective_modifiers(&chord.modifiers(), &possibly_held);
        for &hotkey in bindings {
            if hotkey.matches(primary_key, eff) {
                conflicts.push(HotkeyConflict::ActionConflictsWithHotkey {
                    action_index: i,
                    action_chord: chord,
                    hotkey,
                    held_context: eff,
                });
            }
        }
    }

    conflicts
}

/// Fail-safe runtime guard invoked before dispatching a keyboard chord.
///
/// Only blocks *automation dispatch*; incoming `EmergencyStop` hotkey events are always
/// honored and never filtered by this guard.
#[derive(Debug, Clone)]
pub struct RuntimeHotkeyGuard {
    bindings: Vec<HotkeyBinding>,
}

impl RuntimeHotkeyGuard {
    pub fn new(bindings: Vec<HotkeyBinding>) -> Self {
        Self { bindings }
    }

    /// Refuses dispatch when `chord` combined with any currently tracked held modifiers
    /// could match a registered control hotkey.
    pub fn check_dispatch(
        &self,
        chord: KeyChord,
        tracked_held: &[KeyboardInput],
    ) -> Result<(), HotkeyConflict> {
        let Some(primary_key) = chord.primary_key() else {
            return Ok(());
        };

        let held_mods: Vec<Modifier> = tracked_held
            .iter()
            .filter_map(|input| match *input {
                KeyboardInput::Modifier(m) => Some(m),
                KeyboardInput::Key(_) => None,
            })
            .collect();

        let eff = effective_modifiers(&chord.modifiers(), &held_mods);
        for &hotkey in &self.bindings {
            if hotkey.matches(primary_key, eff) {
                return Err(HotkeyConflict::ActionConflictsWithHotkey {
                    action_index: 0,
                    action_chord: chord,
                    hotkey,
                    held_context: eff,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn duplicate_control_bindings_detected_ignoring_left_right() {
        let a = HotkeyBinding::from_chord(
            ControlHotkeyRole::Toggle,
            KeyChord::new(&[Modifier::LeftCtrl], Key::F9).unwrap(),
        )
        .unwrap();
        let b = HotkeyBinding::from_chord(
            ControlHotkeyRole::EmergencyStop,
            KeyChord::new(&[Modifier::RightCtrl], Key::F9).unwrap(),
        )
        .unwrap();
        let conflicts = validate_hotkey_bindings(&[a, b]);
        assert_eq!(conflicts.len(), 1);
        assert!(matches!(
            conflicts[0],
            HotkeyConflict::DuplicateControlBindings { .. }
        ));
    }

    #[test]
    fn bare_key_hotkey_conflicts_with_bare_and_modified_actions() {
        let bindings = HotkeyBinding::default_bindings();
        let actions = [
            KeyboardAction::press(KeyChord::key(Key::F9)),
            KeyboardAction::press(KeyChord::new(&[Modifier::LeftCtrl], Key::F9).unwrap()),
        ];
        let conflicts = validate_actions_against_hotkeys(&actions, &bindings);
        assert_eq!(conflicts.len(), 2);
        assert!(conflicts[0].to_string().contains("Emergency Stop"));
        assert!(conflicts[1].to_string().contains("Emergency Stop"));
    }

    #[test]
    fn modified_hotkey_matches_supersets_only() {
        let bindings = vec![
            HotkeyBinding::from_chord(
                ControlHotkeyRole::EmergencyStop,
                KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::F9).unwrap(),
            )
            .unwrap(),
        ];

        let actions = [
            // Bare F9 -> does not match Ctrl+Shift+F9
            KeyboardAction::press(KeyChord::key(Key::F9)),
            // Ctrl+F9 -> does not match Ctrl+Shift+F9
            KeyboardAction::press(KeyChord::new(&[Modifier::LeftCtrl], Key::F9).unwrap()),
            // Ctrl+Shift+Alt+F9 -> superset, MUST conflict
            KeyboardAction::press(
                KeyChord::new(
                    &[Modifier::RightCtrl, Modifier::LeftShift, Modifier::LeftAlt],
                    Key::F9,
                )
                .unwrap(),
            ),
        ];
        let conflicts = validate_actions_against_hotkeys(&actions, &bindings);
        assert_eq!(conflicts.len(), 1);
        assert!(matches!(
            conflicts[0],
            HotkeyConflict::ActionConflictsWithHotkey {
                action_index: 2,
                ..
            }
        ));
    }

    #[test]
    fn cross_action_held_modifier_triggers_conflict() {
        let bindings = vec![
            HotkeyBinding::from_chord(
                ControlHotkeyRole::EmergencyStop,
                KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::F9).unwrap(),
            )
            .unwrap(),
        ];
        let actions = [
            // Standalone LeftCtrl held for 500 ms contributes to possibly-held modifiers.
            KeyboardAction::with_hold(
                KeyChord::modifier(Modifier::LeftCtrl),
                Duration::from_millis(500),
            )
            .unwrap(),
            KeyboardAction::press(KeyChord::new(&[Modifier::LeftShift], Key::F9).unwrap()),
        ];
        let conflicts = validate_actions_against_hotkeys(&actions, &bindings);
        assert_eq!(conflicts.len(), 1);
        assert!(matches!(
            conflicts[0],
            HotkeyConflict::ActionConflictsWithHotkey {
                action_index: 1,
                ..
            }
        ));
    }

    #[test]
    fn non_conflicting_normal_actions_pass() {
        let bindings = HotkeyBinding::default_bindings();
        let actions = [
            KeyboardAction::press(KeyChord::key(Key::Space)),
            KeyboardAction::press(KeyChord::new(&[Modifier::LeftCtrl], Key::C).unwrap()),
            KeyboardAction::press(KeyChord::key(Key::Enter)),
        ];
        assert!(validate_actions_against_hotkeys(&actions, &bindings).is_empty());
    }

    #[test]
    fn runtime_guard_blocks_dangerous_dispatch_and_allows_safe_dispatch() {
        let guard = RuntimeHotkeyGuard::new(vec![
            HotkeyBinding::from_chord(
                ControlHotkeyRole::EmergencyStop,
                KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::F9).unwrap(),
            )
            .unwrap(),
        ]);

        // Safe when no modifier is held.
        assert!(guard.check_dispatch(KeyChord::key(Key::F9), &[]).is_ok());
        // Unsafe when Ctrl is tracked held and chord presses Shift+F9.
        let err = guard
            .check_dispatch(
                KeyChord::new(&[Modifier::RightShift], Key::F9).unwrap(),
                &[KeyboardInput::Modifier(Modifier::LeftCtrl)],
            )
            .unwrap_err();
        assert!(matches!(
            err,
            HotkeyConflict::ActionConflictsWithHotkey { .. }
        ));
        // Safe unrelated key even with modifiers held.
        assert!(
            guard
                .check_dispatch(
                    KeyChord::key(Key::Space),
                    &[
                        KeyboardInput::Modifier(Modifier::LeftCtrl),
                        KeyboardInput::Modifier(Modifier::LeftShift),
                    ],
                )
                .is_ok()
        );
    }
}
