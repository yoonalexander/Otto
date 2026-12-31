#![forbid(unsafe_code)]
//! Pure, schema-versioned profile store and CRUD operations.
//!
//! Profiles store only user-configured data ([`EditableAction`] lists and metadata),
//! never runtime ownership, held-input state, or cancellation state. Disk persistence
//! and `portable.flag` resolution belong to P6-4.

pub mod storage;

use std::fmt;
use std::time::Duration;

use crate::app::{EditableAction, default_actions};
use crate::display::TargetWindowRule;
use crate::hotkeys::conflict::HotkeyBinding;
use crate::input::key::{Key, KeyChord, Modifier};
use crate::input::mouse::{MouseButton, MousePosition};

pub use storage::{
    LoadOutcome, StorageError, StorageLocation, StorageMode, export_full_config_json,
    export_profile_json, export_profile_to_path, import_full_config_json, import_profile_from_path,
    import_profile_json, load_store, parse_store, resolve_storage_location, save_atomic,
    serialize_store,
};

/// Current profile store schema version.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Stable identifier for a profile (never relies on display name alone).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProfileId(pub String);

impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Built-in starter profile templates (never auto-start when created).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileTemplate {
    KeepActive,
    FastLeftClicker,
    DashboardRefresh,
}

impl ProfileTemplate {
    pub const ALL: [Self; 3] = [
        Self::KeepActive,
        Self::FastLeftClicker,
        Self::DashboardRefresh,
    ];

    /// Display label and default profile name for this template.
    pub const fn label(self) -> &'static str {
        match self {
            Self::KeepActive => "Keep Active",
            Self::FastLeftClicker => "Fast Left Clicker",
            Self::DashboardRefresh => "Dashboard Refresh",
        }
    }

    /// Starter action list for this template.
    pub fn actions(self) -> Vec<EditableAction> {
        match self {
            Self::KeepActive => vec![
                EditableAction::keyboard(
                    true,
                    KeyChord::modifier(Modifier::RightShift),
                    Duration::from_secs(60),
                    Duration::ZERO,
                )
                .with_name(Some("Tap Right Shift".to_string())),
            ],
            Self::FastLeftClicker => vec![
                EditableAction::mouse(
                    true,
                    MouseButton::Left,
                    MousePosition::Current,
                    false,
                    Duration::from_millis(200),
                    Duration::ZERO,
                )
                .with_name(Some("Left click".to_string())),
            ],
            Self::DashboardRefresh => vec![
                EditableAction::keyboard(
                    true,
                    KeyChord::key(Key::F5),
                    Duration::from_secs(30),
                    Duration::ZERO,
                )
                .with_name(Some("Refresh (F5)".to_string())),
            ],
        }
    }
}

/// A saved automation profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub actions: Vec<EditableAction>,
    /// Optional global hotkey that switches straight to this profile while Idle.
    pub hotkey: Option<HotkeyBinding>,
    /// Optional per-profile target-window rule (persisted and swapped on profile switch).
    pub target_rule: Option<TargetWindowRule>,
}

/// Structured errors returned by [`ProfileStore`] validation and CRUD operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    EmptyName,
    DuplicateName { name: String },
    NotFound { id: ProfileId },
    CannotDeleteLastProfile,
    UnsupportedSchemaVersion { found: u32, supported: u32 },
    InvalidAction { index: usize, detail: String },
    HotkeyConflict { detail: String },
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileError::EmptyName => f.write_str("Profile name cannot be empty."),
            ProfileError::DuplicateName { name } => {
                write!(f, "A profile named '{name}' already exists.")
            }
            ProfileError::NotFound { id } => write!(f, "Profile '{id}' was not found."),
            ProfileError::CannotDeleteLastProfile => {
                f.write_str("Cannot delete the last remaining profile.")
            }
            ProfileError::UnsupportedSchemaVersion { found, supported } => write!(
                f,
                "Profile schema version {found} is newer than supported version {supported}."
            ),
            ProfileError::InvalidAction { index, detail } => {
                write!(f, "Action {} is invalid: {detail}", index + 1)
            }
            ProfileError::HotkeyConflict { detail } => f.write_str(detail),
        }
    }
}

impl std::error::Error for ProfileError {}

/// Persisted application preferences (stored alongside profiles in `config.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppSettings {
    /// `true` for Dark mode (default), `false` for Light mode.
    pub dark_mode: bool,
    /// `true` (default) hides Otto to the system tray on close/minimize; `false` exits on close
    /// and minimizes normally to the taskbar.
    pub minimize_to_tray: bool,
    /// `true` keeps Windows awake via `SetThreadExecutionState` while automation is `Running`.
    pub keep_awake_while_running: bool,
    /// `true` displays a click-through floating status pill in the top-right corner of the
    /// primary monitor while automation is `Running` or `Paused`.
    pub show_running_indicator: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            minimize_to_tray: true,
            keep_awake_while_running: false,
            show_running_indicator: false,
        }
    }
}

/// In-memory collection of profiles with schema versioning and deterministic IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStore {
    pub schema_version: u32,
    pub active_profile_id: ProfileId,
    pub profiles: Vec<Profile>,
    pub settings: AppSettings,
    next_id_seq: u64,
}

impl ProfileStore {
    /// Creates the default store containing a single `"Default"` profile.
    pub fn default_store() -> Self {
        let id = ProfileId("default".to_string());
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            active_profile_id: id.clone(),
            profiles: vec![Profile {
                id,
                name: "Default".to_string(),
                actions: default_actions(),
                hotkey: None,
                target_rule: None,
            }],
            settings: AppSettings::default(),
            next_id_seq: 2,
        }
    }

    /// Constructs and validates a store from persisted parts (computing `next_id_seq`
    /// past any existing `profile-<n>` IDs so future creations never collide).
    pub fn from_parts(
        schema_version: u32,
        active_profile_id: ProfileId,
        profiles: Vec<Profile>,
    ) -> Result<Self, ProfileError> {
        let max_seq = profiles
            .iter()
            .filter_map(|p| p.id.0.strip_prefix("profile-")?.parse::<u64>().ok())
            .max()
            .unwrap_or(1);
        let store = Self {
            schema_version,
            active_profile_id,
            profiles,
            settings: AppSettings::default(),
            next_id_seq: max_seq.saturating_add(1),
        };
        store.validate()?;
        Ok(store)
    }

    /// Returns the currently active profile.
    pub fn active_profile(&self) -> &Profile {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .unwrap_or(&self.profiles[0])
    }

    /// Returns a mutable reference to the currently active profile.
    pub fn active_profile_mut(&mut self) -> &mut Profile {
        if let Some(pos) = self
            .profiles
            .iter()
            .position(|p| p.id == self.active_profile_id)
        {
            &mut self.profiles[pos]
        } else {
            &mut self.profiles[0]
        }
    }

    /// Creates a new profile with a deterministic unique [`ProfileId`].
    pub fn create_profile(
        &mut self,
        name: impl Into<String>,
        actions: Vec<EditableAction>,
    ) -> Result<ProfileId, ProfileError> {
        let trimmed = name.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(ProfileError::EmptyName);
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&trimmed))
        {
            return Err(ProfileError::DuplicateName { name: trimmed });
        }
        validate_actions(&actions)?;

        let id = self.allocate_id();
        self.profiles.push(Profile {
            id: id.clone(),
            name: trimmed,
            actions,
            hotkey: None,
            target_rule: None,
        });
        Ok(id)
    }

    /// Sets or clears a profile's optional global switch hotkey after validating no
    /// collision with global control hotkeys or any other profile's hotkey.
    pub fn set_profile_hotkey(
        &mut self,
        id: &ProfileId,
        hotkey: Option<HotkeyBinding>,
        global_bindings: &[HotkeyBinding],
    ) -> Result<(), ProfileError> {
        let Some(pos) = self.profiles.iter().position(|p| &p.id == id) else {
            return Err(ProfileError::NotFound { id: id.clone() });
        };
        if let Some(binding) = hotkey {
            if let Some(global) = global_bindings
                .iter()
                .find(|g| g.key == binding.key && g.modifiers == binding.modifiers)
            {
                return Err(ProfileError::HotkeyConflict {
                    detail: format!(
                        "Hotkey '{binding}' conflicts with global {} hotkey.",
                        global.role
                    ),
                });
            }
            if let Some(other) = self.profiles.iter().enumerate().find_map(|(i, p)| {
                if i == pos {
                    return None;
                }
                p.hotkey
                    .filter(|h| h.key == binding.key && h.modifiers == binding.modifiers)
                    .map(|_| p)
            }) {
                return Err(ProfileError::HotkeyConflict {
                    detail: format!(
                        "Hotkey '{binding}' is already assigned to profile '{}'.",
                        other.name
                    ),
                });
            }
        }
        self.profiles[pos].hotkey = hotkey;
        Ok(())
    }

    /// Renames an existing profile, rejecting empty or duplicate names on other profiles.
    pub fn rename_profile(
        &mut self,
        id: &ProfileId,
        new_name: impl Into<String>,
    ) -> Result<(), ProfileError> {
        let trimmed = new_name.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(ProfileError::EmptyName);
        }
        let Some(pos) = self.profiles.iter().position(|p| &p.id == id) else {
            return Err(ProfileError::NotFound { id: id.clone() });
        };
        if self
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| i != pos && p.name.eq_ignore_ascii_case(&trimmed))
        {
            return Err(ProfileError::DuplicateName { name: trimmed });
        }
        self.profiles[pos].name = trimmed;
        Ok(())
    }

    /// Deletes a profile by ID.
    ///
    /// Refuses to delete the last remaining profile. If the deleted profile was active,
    /// switches `active_profile_id` deterministically to the first remaining profile.
    pub fn delete_profile(&mut self, id: &ProfileId) -> Result<(), ProfileError> {
        let Some(pos) = self.profiles.iter().position(|p| &p.id == id) else {
            return Err(ProfileError::NotFound { id: id.clone() });
        };
        if self.profiles.len() <= 1 {
            return Err(ProfileError::CannotDeleteLastProfile);
        }
        self.profiles.remove(pos);
        if &self.active_profile_id == id {
            self.active_profile_id = self.profiles[0].id.clone();
        }
        Ok(())
    }

    /// Selects the active profile by ID.
    pub fn select_profile(&mut self, id: &ProfileId) -> Result<&Profile, ProfileError> {
        let Some(pos) = self.profiles.iter().position(|p| &p.id == id) else {
            return Err(ProfileError::NotFound { id: id.clone() });
        };
        self.active_profile_id = id.clone();
        Ok(&self.profiles[pos])
    }

    /// Moves the profile at index `from` to index `to`, preserving `active_profile_id`.
    /// Returns the resulting index (`Ok(from)` when `from == to`).
    pub fn reorder_profile(&mut self, from: usize, to: usize) -> Result<usize, ProfileError> {
        let len = self.profiles.len();
        if from >= len || to >= len {
            return Err(ProfileError::NotFound {
                id: ProfileId(format!("index-{from}->{to}")),
            });
        }
        if from == to {
            return Ok(from);
        }
        let moved = self.profiles.remove(from);
        self.profiles.insert(to, moved);
        Ok(to)
    }

    /// Returns a unique case-insensitive profile name derived from `base_name`
    /// (e.g. `"Default (copy)"`, `"Default (copy 2)"`, or `"Keep Active (2)"`).
    pub fn unique_name_with_suffix(&self, base_name: &str, suffix: &str) -> String {
        let trimmed = base_name.trim();
        let first = format!("{trimmed} ({suffix})");
        if !self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&first))
        {
            return first;
        }
        let mut n = 2u32;
        loop {
            let candidate = format!("{trimmed} ({suffix} {n})");
            if !self
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&candidate))
            {
                return candidate;
            }
            n = n.saturating_add(1);
        }
    }

    /// Returns `base_name` if unused (case-insensitive), otherwise `"<base_name> (2)"`, etc.
    pub fn unique_name(&self, base_name: &str) -> String {
        let trimmed = base_name.trim();
        if !self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(trimmed))
        {
            return trimmed.to_string();
        }
        let mut n = 2u32;
        loop {
            let candidate = format!("{trimmed} ({n})");
            if !self
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&candidate))
            {
                return candidate;
            }
            n = n.saturating_add(1);
        }
    }

    /// Duplicates an existing profile's actions with a unique `"Name (copy)"` / `"Name (copy 2)"`
    /// name and returns the newly created [`ProfileId`].
    pub fn duplicate_profile(&mut self, id: &ProfileId) -> Result<ProfileId, ProfileError> {
        let Some(src) = self.profiles.iter().find(|p| &p.id == id) else {
            return Err(ProfileError::NotFound { id: id.clone() });
        };
        let new_name = self.unique_name_with_suffix(&src.name, "copy");
        let actions = src.actions.clone();
        let target_rule = src.target_rule.clone();
        let new_id = self.create_profile(new_name, actions)?;
        if let Some(p) = self.profiles.iter_mut().find(|p| p.id == new_id) {
            p.target_rule = target_rule;
        }
        Ok(new_id)
    }

    /// Validates schema version, profile list integrity, unique names, and action validity.
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(ProfileError::UnsupportedSchemaVersion {
                found: self.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }
        if self.profiles.is_empty() {
            return Err(ProfileError::CannotDeleteLastProfile);
        }
        if !self.profiles.iter().any(|p| p.id == self.active_profile_id) {
            return Err(ProfileError::NotFound {
                id: self.active_profile_id.clone(),
            });
        }
        for i in 0..self.profiles.len() {
            let p = &self.profiles[i];
            if p.name.trim().is_empty() {
                return Err(ProfileError::EmptyName);
            }
            for other in &self.profiles[(i + 1)..] {
                if p.name.eq_ignore_ascii_case(&other.name) {
                    return Err(ProfileError::DuplicateName {
                        name: p.name.clone(),
                    });
                }
            }
            validate_actions(&p.actions)?;
        }
        Ok(())
    }

    fn allocate_id(&mut self) -> ProfileId {
        loop {
            let candidate = ProfileId(format!("profile-{}", self.next_id_seq));
            self.next_id_seq = self.next_id_seq.saturating_add(1);
            if !self.profiles.iter().any(|p| p.id == candidate) {
                return candidate;
            }
        }
    }
}

fn validate_actions(actions: &[EditableAction]) -> Result<(), ProfileError> {
    for (index, action) in actions.iter().enumerate() {
        if let Err(detail) = action.to_interval_action() {
            return Err(ProfileError::InvalidAction { index, detail });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::key::{Key, KeyChord};
    use std::time::Duration;

    fn sample_action(key: Key, secs: u64) -> EditableAction {
        EditableAction::keyboard(
            true,
            KeyChord::key(key),
            Duration::from_secs(secs),
            Duration::ZERO,
        )
    }

    #[test]
    fn default_store_is_valid_with_default_active_profile() {
        let store = ProfileStore::default_store();
        assert_eq!(store.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(store.active_profile().id, ProfileId("default".to_string()));
        assert_eq!(store.active_profile().name, "Default");
        assert!(store.validate().is_ok());
    }

    #[test]
    fn create_select_rename_and_delete_lifecycle() {
        let mut store = ProfileStore::default_store();
        let work_id = store
            .create_profile("  Work Routine  ", vec![sample_action(Key::A, 5)])
            .unwrap();
        assert_eq!(work_id, ProfileId("profile-2".to_string()));

        store.select_profile(&work_id).unwrap();
        assert_eq!(store.active_profile().name, "Work Routine");

        store.rename_profile(&work_id, "Office").unwrap();
        assert_eq!(store.active_profile().name, "Office");

        // Deleting active profile falls back deterministically to first remaining profile.
        store.delete_profile(&work_id).unwrap();
        assert_eq!(store.profiles.len(), 1);
        assert_eq!(store.active_profile().id, ProfileId("default".to_string()));
        assert!(store.validate().is_ok());
    }

    #[test]
    fn rejects_empty_duplicate_unknown_and_last_profile_delete() {
        let mut store = ProfileStore::default_store();
        assert_eq!(
            store.create_profile("   ", vec![]).unwrap_err(),
            ProfileError::EmptyName
        );
        assert_eq!(
            store.create_profile("default", vec![]).unwrap_err(),
            ProfileError::DuplicateName {
                name: "default".to_string()
            }
        );

        let missing = ProfileId("missing".to_string());
        assert_eq!(
            store.select_profile(&missing).unwrap_err(),
            ProfileError::NotFound {
                id: missing.clone()
            }
        );
        assert_eq!(
            store.rename_profile(&missing, "New").unwrap_err(),
            ProfileError::NotFound {
                id: missing.clone()
            }
        );
        assert_eq!(
            store.delete_profile(&missing).unwrap_err(),
            ProfileError::NotFound { id: missing }
        );

        let default_id = ProfileId("default".to_string());
        assert_eq!(
            store.delete_profile(&default_id).unwrap_err(),
            ProfileError::CannotDeleteLastProfile
        );
    }

    #[test]
    fn validate_rejects_newer_schema_and_invalid_actions() {
        let mut store = ProfileStore::default_store();
        store.schema_version = CURRENT_SCHEMA_VERSION + 1;
        assert_eq!(
            store.validate().unwrap_err(),
            ProfileError::UnsupportedSchemaVersion {
                found: CURRENT_SCHEMA_VERSION + 1,
                supported: CURRENT_SCHEMA_VERSION,
            }
        );

        store.schema_version = CURRENT_SCHEMA_VERSION;
        store
            .active_profile_mut()
            .actions
            .push(EditableAction::keyboard(
                true,
                KeyChord::key(Key::B),
                Duration::ZERO,
                Duration::ZERO,
            ));
        assert!(matches!(
            store.validate().unwrap_err(),
            ProfileError::InvalidAction { index: 2, .. }
        ));
    }

    #[test]
    fn duplicate_profile_creates_unique_copy_names_with_cloned_actions() {
        let mut store = ProfileStore::default_store();
        let default_id = ProfileId("default".to_string());
        let expected_actions = store.active_profile().actions.clone();

        let copy1 = store.duplicate_profile(&default_id).unwrap();
        let copy2 = store.duplicate_profile(&default_id).unwrap();

        let p1 = store.profiles.iter().find(|p| p.id == copy1).unwrap();
        let p2 = store.profiles.iter().find(|p| p.id == copy2).unwrap();
        assert_eq!(p1.name, "Default (copy)");
        assert_eq!(p2.name, "Default (copy 2)");
        assert_eq!(p1.actions, expected_actions);
        assert_eq!(p2.actions, expected_actions);
        store.validate().unwrap();
    }

    #[test]
    fn all_templates_validate_and_have_no_default_hotkey_conflicts() {
        use crate::hotkeys::conflict::{HotkeyBinding, validate_actions_against_hotkeys};

        let bindings = HotkeyBinding::default_bindings();
        let mut store = ProfileStore::default_store();
        for template in ProfileTemplate::ALL {
            let id = store
                .create_profile(template.label(), template.actions())
                .unwrap();
            let profile = store.profiles.iter().find(|p| p.id == id).unwrap();
            let kb_actions: Vec<_> = profile
                .actions
                .iter()
                .filter_map(|a| match a.to_interval_action().unwrap().target {
                    crate::automation::engine::ActionTarget::Keyboard(kb) => Some(kb),
                    _ => None,
                })
                .collect();
            let conflicts = validate_actions_against_hotkeys(&kb_actions, &bindings);
            assert!(
                conflicts.is_empty(),
                "template {:?} conflicted with default hotkeys: {conflicts:?}",
                template
            );
        }
        store.validate().unwrap();
    }

    #[test]
    fn reorder_profile_moves_items_preserves_active_and_checks_bounds() {
        let mut store = ProfileStore::default_store();
        let p2 = store.create_profile("Second", vec![]).unwrap();
        let p3 = store.create_profile("Third", vec![]).unwrap();
        store.select_profile(&p2).unwrap();

        fn names(s: &ProfileStore) -> Vec<&str> {
            s.profiles.iter().map(|p| p.name.as_str()).collect()
        }
        assert_eq!(names(&store), vec!["Default", "Second", "Third"]);

        // Move down: 0 -> 2
        assert_eq!(store.reorder_profile(0, 2).unwrap(), 2);
        assert_eq!(names(&store), vec!["Second", "Third", "Default"]);
        assert_eq!(store.active_profile_id, p2);

        // Move up: 2 -> 0
        assert_eq!(store.reorder_profile(2, 0).unwrap(), 0);
        assert_eq!(names(&store), vec!["Default", "Second", "Third"]);
        assert_eq!(store.active_profile_id, p2);

        // Same index is a no-op
        assert_eq!(store.reorder_profile(1, 1).unwrap(), 1);
        assert_eq!(names(&store), vec!["Default", "Second", "Third"]);

        // Select third and move it up to confirm active ID follows
        store.select_profile(&p3).unwrap();
        assert_eq!(store.reorder_profile(2, 0).unwrap(), 0);
        assert_eq!(store.active_profile_id, p3);
        assert_eq!(store.active_profile().name, "Third");

        // Out-of-bounds rejected cleanly
        assert!(store.reorder_profile(3, 0).is_err());
        assert!(store.reorder_profile(0, 3).is_err());
    }
}
