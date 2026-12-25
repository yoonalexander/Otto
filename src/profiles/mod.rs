#![forbid(unsafe_code)]
//! Pure, schema-versioned profile store and CRUD operations.
//!
//! Profiles store only user-configured data ([`EditableAction`] lists and metadata),
//! never runtime ownership, held-input state, or cancellation state. Disk persistence
//! and `portable.flag` resolution belong to P6-4.

pub mod storage;

use std::fmt;

use crate::app::{EditableAction, default_actions};

pub use storage::{
    LoadOutcome, StorageError, StorageLocation, StorageMode, export_profile_json,
    export_profile_to_path, import_profile_from_path, import_profile_json, load_store, parse_store,
    resolve_storage_location, save_atomic, serialize_store,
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

/// A saved automation profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub actions: Vec<EditableAction>,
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
        }
    }
}

impl std::error::Error for ProfileError {}

/// In-memory collection of profiles with schema versioning and deterministic IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStore {
    pub schema_version: u32,
    pub active_profile_id: ProfileId,
    pub profiles: Vec<Profile>,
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
            }],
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
        });
        Ok(id)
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
}
