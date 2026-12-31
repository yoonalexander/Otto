#![forbid(unsafe_code)]
//! Resilient config storage: mode resolution (`%LOCALAPPDATA%\Otto` vs `portable.flag`),
//! dependency-free strict JSON codec, atomic writes, and corruption recovery.

use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::app::{
    ActionId, ActionTrigger, DEFAULT_CLICK_SPACING, EditableAction, EditableActionKind,
    ensure_unique_action_ids,
};
use crate::input::key::{Key, KeyChord, Modifier};
use crate::input::mouse::{MouseButton, MousePosition};

use super::{AppSettings, CURRENT_SCHEMA_VERSION, Profile, ProfileError, ProfileId, ProfileStore};

const CONFIG_FILE_NAME: &str = "config.json";
const TEMP_FILE_NAME: &str = "config.json.tmp";
const BACKUP_FILE_NAME: &str = "config.json.bak";
/// Maximum allowed JSON object/array nesting depth to guard against stack overflow on
/// untrusted or malformed input.
const MAX_JSON_DEPTH: usize = 32;

/// Configuration storage mode decided solely by `portable.flag` next to `Otto.exe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMode {
    Default,
    Portable,
}

impl StorageMode {
    pub const fn label(self) -> &'static str {
        match self {
            StorageMode::Default => "default",
            StorageMode::Portable => "portable",
        }
    }
}

/// Resolved config directory and file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLocation {
    pub mode: StorageMode,
    pub dir: PathBuf,
    pub config_path: PathBuf,
}

/// Errors produced by storage path resolution, parsing, or saving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    MissingLocalAppData,
    NotWritable {
        dir: PathBuf,
        mode: StorageMode,
        detail: String,
    },
    Corrupt {
        detail: String,
    },
    UnsupportedSchemaVersion {
        found: u32,
        supported: u32,
    },
    InvalidStore(ProfileError),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::MissingLocalAppData => {
                f.write_str("Could not determine %LOCALAPPDATA% for Otto configuration.")
            }
            StorageError::NotWritable { dir, mode, detail } => {
                if *mode == StorageMode::Portable {
                    write!(
                        f,
                        "Configuration folder '{}' ({} mode) is not writable ({detail}). \
                         Move Otto to a writable folder or remove portable.flag.",
                        dir.display(),
                        mode.label()
                    )
                } else {
                    write!(
                        f,
                        "Configuration folder '{}' ({} mode) is not writable ({detail}).",
                        dir.display(),
                        mode.label()
                    )
                }
            }
            StorageError::Corrupt { detail } => {
                write!(f, "Configuration file is corrupt or invalid: {detail}")
            }
            StorageError::UnsupportedSchemaVersion { found, supported } => write!(
                f,
                "Configuration schema version {found} is newer than supported version {supported}."
            ),
            StorageError::InvalidStore(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for StorageError {}

/// Outcome of [`load_store`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    Loaded {
        store: ProfileStore,
    },
    DefaultLoaded {
        store: ProfileStore,
        warning: Option<String>,
    },
    ReadOnlyUnsupportedVersion {
        found: u32,
        supported: u32,
        warning: String,
    },
    RecoveredFromCorruption {
        store: ProfileStore,
        backup_path: Option<PathBuf>,
        warning: String,
    },
}

/// Resolves config directory strictly per `docs/ARCHITECTURE.md` §2:
/// - `Portable` **only** when `exe_dir/portable.flag` exists.
/// - Otherwise `Default` at `<local_app_data>/Otto`.
pub fn resolve_storage_location(
    exe_dir: &Path,
    local_app_data: Option<&Path>,
) -> Result<StorageLocation, StorageError> {
    if exe_dir.join("portable.flag").exists() {
        let dir = exe_dir.to_path_buf();
        let config_path = dir.join(CONFIG_FILE_NAME);
        return Ok(StorageLocation {
            mode: StorageMode::Portable,
            dir,
            config_path,
        });
    }
    let Some(base) = local_app_data else {
        return Err(StorageError::MissingLocalAppData);
    };
    let dir = base.join("Otto");
    let config_path = dir.join(CONFIG_FILE_NAME);
    Ok(StorageLocation {
        mode: StorageMode::Default,
        dir,
        config_path,
    })
}

/// Saves `store` atomically into `location.config_path` via a temp file in the same dir.
pub fn save_atomic(location: &StorageLocation, store: &ProfileStore) -> Result<(), StorageError> {
    store.validate().map_err(|err| match err {
        ProfileError::UnsupportedSchemaVersion { found, supported } => {
            StorageError::UnsupportedSchemaVersion { found, supported }
        }
        other => StorageError::InvalidStore(other),
    })?;

    fs::create_dir_all(&location.dir).map_err(|e| StorageError::NotWritable {
        dir: location.dir.clone(),
        mode: location.mode,
        detail: e.to_string(),
    })?;

    let json = serialize_store(store);
    let tmp_path = location.dir.join(TEMP_FILE_NAME);
    let bak_path = location.dir.join(BACKUP_FILE_NAME);

    {
        let mut file = File::create(&tmp_path).map_err(|e| StorageError::NotWritable {
            dir: location.dir.clone(),
            mode: location.mode,
            detail: e.to_string(),
        })?;
        file.write_all(json.as_bytes())
            .map_err(|e| StorageError::NotWritable {
                dir: location.dir.clone(),
                mode: location.mode,
                detail: e.to_string(),
            })?;
        file.sync_all().map_err(|e| StorageError::NotWritable {
            dir: location.dir.clone(),
            mode: location.mode,
            detail: e.to_string(),
        })?;
    }

    // Windows `fs::rename` fails if the destination already exists. Rotate up to 3 rolling
    // backups (`config.json.bak`, `.bak.1`, `.bak.2`) best-effort before replacing.
    let had_existing = location.config_path.exists();
    if had_existing {
        let bak1 = location.dir.join(format!("{BACKUP_FILE_NAME}.1"));
        let bak2 = location.dir.join(format!("{BACKUP_FILE_NAME}.2"));
        if bak1.exists() {
            let _ = fs::remove_file(&bak2);
            let _ = fs::rename(&bak1, &bak2);
        }
        if bak_path.exists() {
            let _ = fs::remove_file(&bak1);
            let _ = fs::rename(&bak_path, &bak1);
        }
        fs::rename(&location.config_path, &bak_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            StorageError::NotWritable {
                dir: location.dir.clone(),
                mode: location.mode,
                detail: e.to_string(),
            }
        })?;
    }

    if let Err(e) = fs::rename(&tmp_path, &location.config_path) {
        if had_existing {
            let _ = fs::rename(&bak_path, &location.config_path);
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(StorageError::NotWritable {
            dir: location.dir.clone(),
            mode: location.mode,
            detail: e.to_string(),
        });
    }

    Ok(())
}

/// Loads `location.config_path` with resilient handling for missing, lingering `.bak`
/// recovery after mid-save crash, corrupt, and newer schema-version files.
pub fn load_store(location: &StorageLocation) -> LoadOutcome {
    if !location.config_path.exists() {
        let bak_path = location.dir.join(BACKUP_FILE_NAME);
        if bak_path.exists() {
            if let Ok(bak_content) = fs::read_to_string(&bak_path)
                && let Ok(store) = parse_store(&bak_content)
            {
                let _ = fs::rename(&bak_path, &location.config_path);
                return LoadOutcome::Loaded { store };
            }
            return LoadOutcome::DefaultLoaded {
                store: ProfileStore::default_store(),
                warning: Some(format!(
                    "Configuration '{}' was missing and backup '{}' was corrupt; defaults loaded.",
                    location.config_path.display(),
                    bak_path.display()
                )),
            };
        }
        return LoadOutcome::DefaultLoaded {
            store: ProfileStore::default_store(),
            warning: None,
        };
    }

    let content = match fs::read_to_string(&location.config_path) {
        Ok(text) => text,
        Err(err) => {
            let backup_path = backup_corrupt_file(&location.config_path);
            return LoadOutcome::RecoveredFromCorruption {
                store: ProfileStore::default_store(),
                backup_path,
                warning: format!(
                    "Could not read '{}' ({err}); defaults loaded.",
                    location.config_path.display()
                ),
            };
        }
    };

    match parse_store(&content) {
        Ok(store) => LoadOutcome::Loaded { store },
        Err(StorageError::UnsupportedSchemaVersion { found, supported }) => {
            LoadOutcome::ReadOnlyUnsupportedVersion {
                found,
                supported,
                warning: format!(
                    "Configuration '{}' uses newer schema version {found} (supported: {supported}); \
                     opened read-only and will not be overwritten.",
                    location.config_path.display()
                ),
            }
        }
        Err(err) => {
            let backup_path = backup_corrupt_file(&location.config_path);
            LoadOutcome::RecoveredFromCorruption {
                store: ProfileStore::default_store(),
                backup_path,
                warning: format!(
                    "Configuration '{}' was corrupt ({err}); renamed backup saved and defaults loaded.",
                    location.config_path.display()
                ),
            }
        }
    }
}

fn backup_corrupt_file(path: &Path) -> Option<PathBuf> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let backup = path.with_file_name(format!("{CONFIG_FILE_NAME}.bad-{secs}"));
    if fs::rename(path, &backup).is_ok() {
        Some(backup)
    } else {
        None
    }
}

fn modifier_token(m: Modifier) -> &'static str {
    match m {
        Modifier::LeftCtrl => "LeftCtrl",
        Modifier::RightCtrl => "RightCtrl",
        Modifier::LeftShift => "LeftShift",
        Modifier::RightShift => "RightShift",
        Modifier::LeftAlt => "LeftAlt",
        Modifier::RightAlt => "RightAlt",
        Modifier::LeftWin => "LeftWin",
        Modifier::RightWin => "RightWin",
    }
}

fn parse_modifier_token(token: &str) -> Result<Modifier, StorageError> {
    match token {
        "LeftCtrl" => Ok(Modifier::LeftCtrl),
        "RightCtrl" => Ok(Modifier::RightCtrl),
        "LeftShift" => Ok(Modifier::LeftShift),
        "RightShift" => Ok(Modifier::RightShift),
        "LeftAlt" => Ok(Modifier::LeftAlt),
        "RightAlt" => Ok(Modifier::RightAlt),
        "LeftWin" => Ok(Modifier::LeftWin),
        "RightWin" => Ok(Modifier::RightWin),
        other => Err(StorageError::Corrupt {
            detail: format!("unknown modifier '{other}'"),
        }),
    }
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serializes a [`ProfileStore`] to readable JSON without external crates.
pub fn serialize_store(store: &ProfileStore) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!(
        "  \"schema_version\": {},\n",
        store.schema_version
    ));
    out.push_str(&format!(
        "  \"settings\": {{\n    \"theme\": \"{}\",\n    \"minimize_to_tray\": {},\n    \"keep_awake_while_running\": {},\n    \"show_running_indicator\": {}\n  }},\n",
        if store.settings.dark_mode {
            "dark"
        } else {
            "light"
        },
        store.settings.minimize_to_tray,
        store.settings.keep_awake_while_running,
        store.settings.show_running_indicator
    ));
    out.push_str("  \"active_profile_id\": ");
    write_json_string(&mut out, &store.active_profile_id.0);
    out.push_str(",\n  \"profiles\": [\n");

    for (pi, profile) in store.profiles.iter().enumerate() {
        out.push_str("    {\n      \"id\": ");
        write_json_string(&mut out, &profile.id.0);
        out.push_str(",\n      \"name\": ");
        write_json_string(&mut out, &profile.name);
        if let Some(hk) = profile.hotkey {
            out.push_str(",\n      \"hotkey\": { \"modifiers\": [");
            let mut mods: Vec<&str> = Vec::new();
            if hk.modifiers.ctrl {
                mods.push("Ctrl");
            }
            if hk.modifiers.alt {
                mods.push("Alt");
            }
            if hk.modifiers.shift {
                mods.push("Shift");
            }
            if hk.modifiers.win {
                mods.push("Win");
            }
            for (mi, m) in mods.iter().enumerate() {
                if mi > 0 {
                    out.push_str(", ");
                }
                write_json_string(&mut out, m);
            }
            out.push_str("], \"key\": ");
            write_json_string(&mut out, hk.key.label());
            out.push_str(" }");
        }
        if let Some(ref rule) = profile.target_rule {
            out.push_str(",\n      \"target_rule\": ");
            out.push_str(&serialize_target_rule_json(rule));
        }
        out.push_str(",\n      \"actions\": [\n");

        for (ai, action) in profile.actions.iter().enumerate() {
            let interval_ms = action.interval.as_millis() as u64;
            let hold_ms = action.hold.as_millis() as u64;
            out.push_str("        {\n");
            if !action.id.is_empty() {
                out.push_str("          \"id\": ");
                write_json_string(&mut out, action.id.as_str());
                out.push_str(",\n");
            }
            out.push_str(&format!("          \"enabled\": {},\n", action.enabled));
            if let Some(action_name) = action
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push_str("          \"name\": ");
                write_json_string(&mut out, action_name);
                out.push_str(",\n");
            }

            match &action.kind {
                EditableActionKind::Keyboard { chord }
                | EditableActionKind::KeyDown { chord }
                | EditableActionKind::KeyUp { chord } => {
                    out.push_str("          \"type\": \"keyboard\",\n");
                    match &action.kind {
                        EditableActionKind::KeyDown { .. } => {
                            out.push_str("          \"key_mode\": \"down\",\n");
                        }
                        EditableActionKind::KeyUp { .. } => {
                            out.push_str("          \"key_mode\": \"up\",\n");
                        }
                        _ => {}
                    }
                    if let Some(standalone) = chord.standalone_modifier() {
                        out.push_str("          \"key\": null,\n          \"modifiers\": [");
                        write_json_string(&mut out, modifier_token(standalone));
                        out.push_str("],\n");
                    } else {
                        let key_label = chord.primary_key().map(|k| k.label()).unwrap_or("");
                        out.push_str("          \"key\": ");
                        write_json_string(&mut out, key_label);
                        out.push_str(",\n          \"modifiers\": [");
                        for (mi, m) in chord.modifiers().iter().enumerate() {
                            if mi > 0 {
                                out.push_str(", ");
                            }
                            write_json_string(&mut out, modifier_token(m));
                        }
                        out.push_str("],\n");
                    }
                }
                EditableActionKind::Mouse {
                    button,
                    position,
                    restore_cursor,
                    clicks,
                    click_spacing,
                } => {
                    out.push_str("          \"type\": \"mouse\",\n");
                    out.push_str("          \"button\": ");
                    write_json_string(&mut out, button.label());
                    match position {
                        MousePosition::Current => {
                            out.push_str(",\n          \"position\": \"current\",\n");
                        }
                        MousePosition::Fixed { x, y } => {
                            out.push_str(&format!(
                                ",\n          \"position\": {{\"x\": {x}, \"y\": {y}}},\n"
                            ));
                        }
                        MousePosition::Relative { dx, dy } => {
                            out.push_str(&format!(
                                ",\n          \"position\": {{\"dx\": {dx}, \"dy\": {dy}}},\n"
                            ));
                        }
                    }
                    out.push_str(&format!(
                        "          \"restore_cursor\": {restore_cursor},\n"
                    ));
                    out.push_str(&format!("          \"clicks\": {clicks},\n"));
                    out.push_str(&format!(
                        "          \"click_spacing_ms\": {},\n",
                        click_spacing.as_millis() as u64
                    ));
                }
                EditableActionKind::MouseMove { position } => {
                    out.push_str("          \"type\": \"mouse_move\",\n");
                    match position {
                        MousePosition::Current => {
                            out.push_str("          \"position\": \"current\",\n");
                        }
                        MousePosition::Fixed { x, y } => {
                            out.push_str(&format!(
                                "          \"position\": {{\"x\": {x}, \"y\": {y}}},\n"
                            ));
                        }
                        MousePosition::Relative { dx, dy } => {
                            out.push_str(&format!(
                                "          \"position\": {{\"dx\": {dx}, \"dy\": {dy}}},\n"
                            ));
                        }
                    }
                }
                EditableActionKind::MouseDrag {
                    button,
                    start,
                    end,
                    duration_ms,
                    steps,
                    restore_cursor,
                } => {
                    out.push_str("          \"type\": \"mouse_drag\",\n");
                    out.push_str("          \"button\": ");
                    write_json_string(&mut out, button.label());
                    for (field, pos) in [("start", start), ("end", end)] {
                        match pos {
                            MousePosition::Current => {
                                out.push_str(&format!(",\n          \"{field}\": \"current\""));
                            }
                            MousePosition::Fixed { x, y } => {
                                out.push_str(&format!(
                                    ",\n          \"{field}\": {{\"x\": {x}, \"y\": {y}}}"
                                ));
                            }
                            MousePosition::Relative { dx, dy } => {
                                out.push_str(&format!(
                                    ",\n          \"{field}\": {{\"dx\": {dx}, \"dy\": {dy}}}"
                                ));
                            }
                        }
                    }
                    out.push_str(&format!(
                        ",\n          \"duration_ms\": {duration_ms},\n          \"steps\": {steps},\n          \"restore_cursor\": {restore_cursor},\n"
                    ));
                }
                EditableActionKind::Scroll { vertical, delta } => {
                    let axis = if *vertical { "vertical" } else { "horizontal" };
                    out.push_str("          \"type\": \"scroll\",\n");
                    out.push_str(&format!("          \"axis\": \"{axis}\",\n"));
                    out.push_str(&format!("          \"delta\": {delta},\n"));
                }
                EditableActionKind::TypeText { text } => {
                    out.push_str("          \"type\": \"type_text\",\n");
                    out.push_str("          \"text\": ");
                    write_json_string(&mut out, text);
                    out.push_str(",\n");
                }
            }

            match action.trigger {
                ActionTrigger::Interval => {}
                ActionTrigger::OnStart => {
                    out.push_str("          \"trigger\": {\"kind\": \"on_start\"},\n");
                }
                ActionTrigger::OnCompletion => {
                    out.push_str("          \"trigger\": {\"kind\": \"on_completion\"},\n");
                }
                ActionTrigger::AfterElapsed { elapsed_ms } => {
                    out.push_str(&format!(
                        "          \"trigger\": {{\"kind\": \"after_elapsed\", \"elapsed_ms\": {elapsed_ms}}},\n"
                    ));
                }
                ActionTrigger::Before {
                    target_index,
                    delay,
                } => {
                    out.push_str(&format!(
                        "          \"trigger\": {{\"kind\": \"before\", \"target\": {}, \"delay_ms\": {}}},\n",
                        target_index + 1,
                        delay.as_millis() as u64
                    ));
                }
                ActionTrigger::After {
                    target_index,
                    delay,
                } => {
                    out.push_str(&format!(
                        "          \"trigger\": {{\"kind\": \"after\", \"target\": {}, \"delay_ms\": {}}},\n",
                        target_index + 1,
                        delay.as_millis() as u64
                    ));
                }
                ActionTrigger::Broken {
                    deleted_target_1based,
                } => {
                    out.push_str(&format!(
                        "          \"trigger\": {{\"kind\": \"broken\", \"target\": {deleted_target_1based}}},\n"
                    ));
                }
            }
            out.push_str(&format!("          \"interval_ms\": {interval_ms},\n"));
            out.push_str(&format!("          \"hold_ms\": {hold_ms}\n"));
            out.push_str("        }");
            if ai + 1 < profile.actions.len() {
                out.push(',');
            }
            out.push('\n');
        }

        out.push_str("      ]\n    }");
        if pi + 1 < store.profiles.len() {
            out.push(',');
        }
        out.push('\n');
    }

    out.push_str("  ]\n}\n");
    out
}

/// Strictly parses a JSON string into a validated [`ProfileStore`].
pub fn parse_store(input: &str) -> Result<ProfileStore, StorageError> {
    let mut parser = JsonParser::new(input);
    let root = parser.parse_value()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(StorageError::Corrupt {
            detail: "unexpected trailing content after JSON root".to_string(),
        });
    }

    let obj = root.as_object()?;
    let schema_version_u64 = get_u64(obj, "schema_version")?;
    let schema_version = u32::try_from(schema_version_u64).map_err(|_| StorageError::Corrupt {
        detail: "schema_version out of u32 range".to_string(),
    })?;
    if schema_version > CURRENT_SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: schema_version,
            supported: CURRENT_SCHEMA_VERSION,
        });
    }

    let active_id = ProfileId(get_string(obj, "active_profile_id")?);
    let profiles_arr = get_array(obj, "profiles")?;
    let mut profiles = Vec::with_capacity(profiles_arr.len());

    for item in profiles_arr {
        let p_obj = item.as_object()?;
        let id = ProfileId(get_string(p_obj, "id")?);
        let name = get_string(p_obj, "name")?;
        let actions_arr = get_array(p_obj, "actions")?;
        let mut actions = Vec::with_capacity(actions_arr.len());

        for a_val in actions_arr {
            let a_obj = a_val.as_object()?;
            let enabled = get_bool(a_obj, "enabled")?;
            let interval_ms = get_u64(a_obj, "interval_ms")?;
            let hold_ms = get_u64(a_obj, "hold_ms")?;
            let interval = Duration::from_millis(interval_ms);
            let hold = Duration::from_millis(hold_ms);

            // Backward compatibility: missing "type" defaults to "keyboard".
            let action_type = match a_obj.iter().find(|(k, _)| k == "type") {
                Some((_, v)) => v.as_str()?,
                None => "keyboard",
            };

            let action = match action_type {
                "keyboard" => {
                    let mods_arr = get_array(a_obj, "modifiers")?;
                    let mut mods = Vec::with_capacity(mods_arr.len());
                    for m_val in mods_arr {
                        let token = m_val.as_str()?;
                        mods.push(parse_modifier_token(token)?);
                    }

                    let key_val = get_field(a_obj, "key")?;
                    let chord = match key_val {
                        JsonValue::Null => {
                            if mods.len() != 1 {
                                return Err(StorageError::Corrupt {
                                    detail:
                                        "standalone modifier action must specify exactly one modifier"
                                            .to_string(),
                                });
                            }
                            KeyChord::modifier(mods[0])
                        }
                        JsonValue::String(label) => {
                            let key = Key::ALL
                                .iter()
                                .copied()
                                .find(|k| k.label() == label)
                                .ok_or_else(|| StorageError::Corrupt {
                                    detail: format!("unknown key '{label}'"),
                                })?;
                            KeyChord::new(&mods, key).map_err(|e| StorageError::Corrupt {
                                detail: e.to_string(),
                            })?
                        }
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "'key' must be a string or null".to_string(),
                            });
                        }
                    };
                    let key_mode = match a_obj.iter().find(|(k, _)| k == "key_mode") {
                        None => "tap",
                        Some((_, JsonValue::String(s))) => s.as_str(),
                        Some(_) => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'key_mode' must be \"tap\", \"down\", or \"up\""
                                    .to_string(),
                            });
                        }
                    };
                    match key_mode {
                        "tap" => EditableAction::keyboard(enabled, chord, interval, hold),
                        "down" => EditableAction::key_down(enabled, chord, interval),
                        "up" => EditableAction::key_up(enabled, chord, interval),
                        other => {
                            return Err(StorageError::Corrupt {
                                detail: format!("unknown key_mode '{other}'"),
                            });
                        }
                    }
                }
                "mouse" => {
                    let button_label = get_string(a_obj, "button")?;
                    let button = MouseButton::parse_label(&button_label).ok_or_else(|| {
                        StorageError::Corrupt {
                            detail: format!("unknown mouse button '{button_label}'"),
                        }
                    })?;
                    let position = match get_field(a_obj, "position")? {
                        JsonValue::String(s) if s == "current" => MousePosition::Current,
                        JsonValue::Object(pos_obj) => {
                            if pos_obj.iter().any(|(k, _)| k == "dx") {
                                let dx = get_i32(pos_obj, "dx")?;
                                let dy = get_i32(pos_obj, "dy")?;
                                MousePosition::Relative { dx, dy }
                            } else {
                                let x = get_i32(pos_obj, "x")?;
                                let y = get_i32(pos_obj, "y")?;
                                MousePosition::Fixed { x, y }
                            }
                        }
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "'position' must be \"current\", {\"x\": i32, \"y\": i32}, or {\"dx\": i32, \"dy\": i32}"
                                    .to_string(),
                            });
                        }
                    };
                    let restore_cursor = get_bool(a_obj, "restore_cursor")?;
                    let clicks = match a_obj.iter().find(|(k, _)| k == "clicks") {
                        Some((_, JsonValue::Number(n))) if *n >= 1 => {
                            u32::try_from(*n).map_err(|_| StorageError::Corrupt {
                                detail: "field 'clicks' out of range".to_string(),
                            })?
                        }
                        None => 1,
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'clicks' must be an integer >= 1".to_string(),
                            });
                        }
                    };
                    let click_spacing = match a_obj.iter().find(|(k, _)| k == "click_spacing_ms") {
                        Some((_, JsonValue::Number(n))) if *n >= 0 => {
                            Duration::from_millis(*n as u64)
                        }
                        None => DEFAULT_CLICK_SPACING,
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'click_spacing_ms' must be a non-negative integer"
                                    .to_string(),
                            });
                        }
                    };
                    EditableAction::mouse_multi(
                        enabled,
                        button,
                        position,
                        restore_cursor,
                        clicks,
                        click_spacing,
                        interval,
                        hold,
                    )
                }
                "mouse_move" => {
                    let position = match get_field(a_obj, "position")? {
                        JsonValue::String(s) if s == "current" => MousePosition::Current,
                        JsonValue::Object(pos_obj) => {
                            if pos_obj.iter().any(|(k, _)| k == "dx") {
                                let dx = get_i32(pos_obj, "dx")?;
                                let dy = get_i32(pos_obj, "dy")?;
                                MousePosition::Relative { dx, dy }
                            } else {
                                let x = get_i32(pos_obj, "x")?;
                                let y = get_i32(pos_obj, "y")?;
                                MousePosition::Fixed { x, y }
                            }
                        }
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "'position' must be \"current\", {\"x\": i32, \"y\": i32}, or {\"dx\": i32, \"dy\": i32}"
                                    .to_string(),
                            });
                        }
                    };
                    EditableAction::mouse_move(enabled, position, interval)
                }
                "mouse_drag" => {
                    let button_raw = get_string(a_obj, "button")?;
                    let button = MouseButton::parse_label(&button_raw).ok_or_else(|| {
                        StorageError::Corrupt {
                            detail: format!("unknown mouse button '{button_raw}'"),
                        }
                    })?;
                    let parse_pos_field = |key: &str| -> Result<MousePosition, StorageError> {
                        match get_field(a_obj, key)? {
                            JsonValue::String(s) if s == "current" => Ok(MousePosition::Current),
                            JsonValue::Object(pos_obj) => {
                                if pos_obj.iter().any(|(k, _)| k == "dx") {
                                    Ok(MousePosition::Relative {
                                        dx: get_i32(pos_obj, "dx")?,
                                        dy: get_i32(pos_obj, "dy")?,
                                    })
                                } else {
                                    Ok(MousePosition::Fixed {
                                        x: get_i32(pos_obj, "x")?,
                                        y: get_i32(pos_obj, "y")?,
                                    })
                                }
                            }
                            _ => Err(StorageError::Corrupt {
                                detail: format!(
                                    "'{key}' must be \"current\", {{\"x\": i32, \"y\": i32}}, or {{\"dx\": i32, \"dy\": i32}}"
                                ),
                            }),
                        }
                    };
                    let start = parse_pos_field("start")?;
                    let end = parse_pos_field("end")?;
                    let duration_ms = match a_obj.iter().find(|(k, _)| k == "duration_ms") {
                        Some((_, JsonValue::Number(n))) if *n >= 0 => *n as u64,
                        Some(_) => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'duration_ms' must be a non-negative integer"
                                    .to_string(),
                            });
                        }
                        None => crate::input::mouse::DEFAULT_DRAG_DURATION_MS,
                    };
                    let steps = match a_obj.iter().find(|(k, _)| k == "steps") {
                        Some((_, JsonValue::Number(n))) if *n >= 1 => {
                            u32::try_from(*n).map_err(|_| StorageError::Corrupt {
                                detail: "field 'steps' out of range".to_string(),
                            })?
                        }
                        Some(_) => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'steps' must be a positive integer".to_string(),
                            });
                        }
                        None => crate::input::mouse::DEFAULT_DRAG_STEPS,
                    };
                    let restore_cursor = match a_obj.iter().find(|(k, _)| k == "restore_cursor") {
                        Some((_, JsonValue::Bool(b))) => *b,
                        Some(_) => {
                            return Err(StorageError::Corrupt {
                                detail: "field 'restore_cursor' must be a boolean".to_string(),
                            });
                        }
                        None => false,
                    };
                    EditableAction::mouse_drag(
                        enabled,
                        button,
                        start,
                        end,
                        duration_ms,
                        steps,
                        restore_cursor,
                        interval,
                    )
                }
                "scroll" => {
                    let axis = get_string(a_obj, "axis")?;
                    let vertical = match axis.as_str() {
                        "vertical" => true,
                        "horizontal" => false,
                        other => {
                            return Err(StorageError::Corrupt {
                                detail: format!("unknown scroll axis '{other}'"),
                            });
                        }
                    };
                    let delta = get_i32(a_obj, "delta")?;
                    EditableAction::scroll(enabled, vertical, delta, interval)
                }
                "type_text" => {
                    let text = get_string(a_obj, "text")?;
                    EditableAction::type_text(enabled, text, interval)
                }
                other => {
                    return Err(StorageError::Corrupt {
                        detail: format!("unknown action type '{other}'"),
                    });
                }
            };

            let trigger = match a_obj.iter().find(|(k, _)| k == "trigger") {
                None => ActionTrigger::Interval,
                Some((_, JsonValue::String(s))) if s == "interval" => ActionTrigger::Interval,
                Some((_, JsonValue::Object(t_obj))) => {
                    let kind = get_string(t_obj, "kind")?;
                    if kind == "on_start" {
                        ActionTrigger::OnStart
                    } else if kind == "on_completion" {
                        ActionTrigger::OnCompletion
                    } else if kind == "after_elapsed" {
                        let elapsed_ms = get_u64(t_obj, "elapsed_ms")?;
                        if elapsed_ms == 0
                            || elapsed_ms > crate::automation::engine::MAX_AFTER_ELAPSED_MS
                        {
                            return Err(StorageError::Corrupt {
                                detail: format!(
                                    "trigger 'elapsed_ms' must be between 1 and {}",
                                    crate::automation::engine::MAX_AFTER_ELAPSED_MS
                                ),
                            });
                        }
                        ActionTrigger::AfterElapsed { elapsed_ms }
                    } else {
                        let target_num = get_u64(t_obj, "target")?;
                        if target_num == 0 {
                            return Err(StorageError::Corrupt {
                                detail: "trigger 'target' must be >= 1".to_string(),
                            });
                        }
                        if kind == "broken" {
                            let deleted_target_1based =
                                usize::try_from(target_num).map_err(|_| StorageError::Corrupt {
                                    detail: "trigger 'target' out of range".to_string(),
                                })?;
                            ActionTrigger::Broken {
                                deleted_target_1based,
                            }
                        } else {
                            let delay_ms = get_u64(t_obj, "delay_ms")?;
                            let target_index = usize::try_from(target_num - 1).map_err(|_| {
                                StorageError::Corrupt {
                                    detail: "trigger 'target' out of range".to_string(),
                                }
                            })?;
                            let delay = Duration::from_millis(delay_ms);
                            match kind.as_str() {
                                "before" => ActionTrigger::Before {
                                    target_index,
                                    delay,
                                },
                                "after" => ActionTrigger::After {
                                    target_index,
                                    delay,
                                },
                                other => {
                                    return Err(StorageError::Corrupt {
                                        detail: format!("unknown trigger kind '{other}'"),
                                    });
                                }
                            }
                        }
                    }
                }
                _ => {
                    return Err(StorageError::Corrupt {
                        detail: "'trigger' must be \"interval\" or an object".to_string(),
                    });
                }
            };

            let action_name = match a_obj.iter().find(|(k, _)| k == "name") {
                None | Some((_, JsonValue::Null)) => None,
                Some((_, JsonValue::String(s))) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                Some(_) => {
                    return Err(StorageError::Corrupt {
                        detail: "action field 'name' must be a string or null".to_string(),
                    });
                }
            };

            let action_id = match a_obj.iter().find(|(k, _)| k == "id") {
                None | Some((_, JsonValue::Null)) => ActionId::empty(),
                Some((_, JsonValue::String(s))) => ActionId(s.trim().to_string()),
                Some(_) => {
                    return Err(StorageError::Corrupt {
                        detail: "action field 'id' must be a string or null".to_string(),
                    });
                }
            };

            actions.push(
                action
                    .with_trigger(trigger)
                    .with_name(action_name)
                    .with_id(action_id),
            );
        }

        ensure_unique_action_ids(&mut actions);
        let hotkey = match p_obj.iter().find(|(k, _)| k == "hotkey") {
            None | Some((_, JsonValue::Null)) => None,
            Some((_, JsonValue::Object(h_obj))) => {
                let key_label = get_string(h_obj, "key")?;
                let key = Key::ALL
                    .iter()
                    .copied()
                    .find(|k| k.label().eq_ignore_ascii_case(&key_label))
                    .ok_or_else(|| StorageError::Corrupt {
                        detail: format!("unknown profile hotkey key '{key_label}'"),
                    })?;
                let mut modifiers = crate::hotkeys::conflict::HotkeyModifiers::NONE;
                if let Some((_, mod_val)) = h_obj.iter().find(|(k, _)| k == "modifiers") {
                    match mod_val {
                        JsonValue::Array(arr) => {
                            for item in arr {
                                match item.as_str()? {
                                    m if m.eq_ignore_ascii_case("Ctrl") => modifiers.ctrl = true,
                                    m if m.eq_ignore_ascii_case("Alt") => modifiers.alt = true,
                                    m if m.eq_ignore_ascii_case("Shift") => modifiers.shift = true,
                                    m if m.eq_ignore_ascii_case("Win") => modifiers.win = true,
                                    other => {
                                        return Err(StorageError::Corrupt {
                                            detail: format!(
                                                "unknown profile hotkey modifier '{other}'"
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "profile hotkey 'modifiers' must be an array".to_string(),
                            });
                        }
                    }
                }
                Some(crate::hotkeys::conflict::HotkeyBinding {
                    role: crate::hotkeys::conflict::ControlHotkeyRole::Toggle,
                    key,
                    modifiers,
                })
            }
            Some(_) => {
                return Err(StorageError::Corrupt {
                    detail: "profile field 'hotkey' must be an object or null".to_string(),
                });
            }
        };
        let target_rule = match p_obj.iter().find(|(k, _)| k == "target_rule") {
            None | Some((_, JsonValue::Null)) => None,
            Some((_, JsonValue::Object(r_obj))) => Some(parse_target_rule_object(r_obj)?),
            Some(_) => {
                return Err(StorageError::Corrupt {
                    detail: "profile field 'target_rule' must be an object or null".to_string(),
                });
            }
        };
        profiles.push(Profile {
            id,
            name,
            actions,
            hotkey,
            target_rule,
        });
    }

    let settings = match obj.iter().find(|(k, _)| k == "settings") {
        None | Some((_, JsonValue::Null)) => AppSettings::default(),
        Some((_, JsonValue::Object(s_obj))) => {
            let dark_mode = match s_obj.iter().find(|(k, _)| k == "theme") {
                None => true,
                Some((_, JsonValue::String(s))) if s.eq_ignore_ascii_case("dark") => true,
                Some((_, JsonValue::String(s))) if s.eq_ignore_ascii_case("light") => false,
                Some(_) => {
                    return Err(StorageError::Corrupt {
                        detail: "settings.theme must be \"dark\" or \"light\"".to_string(),
                    });
                }
            };
            let minimize_to_tray = match s_obj.iter().find(|(k, _)| k == "minimize_to_tray") {
                None => true,
                Some((_, JsonValue::Bool(b))) => *b,
                Some(_) => {
                    return Err(StorageError::Corrupt {
                        detail: "settings.minimize_to_tray must be a boolean".to_string(),
                    });
                }
            };
            let keep_awake_while_running =
                match s_obj.iter().find(|(k, _)| k == "keep_awake_while_running") {
                    None => false,
                    Some((_, JsonValue::Bool(b))) => *b,
                    Some(_) => {
                        return Err(StorageError::Corrupt {
                            detail: "settings.keep_awake_while_running must be a boolean"
                                .to_string(),
                        });
                    }
                };
            let show_running_indicator =
                match s_obj.iter().find(|(k, _)| k == "show_running_indicator") {
                    None => false,
                    Some((_, JsonValue::Bool(b))) => *b,
                    Some(_) => {
                        return Err(StorageError::Corrupt {
                            detail: "settings.show_running_indicator must be a boolean".to_string(),
                        });
                    }
                };
            AppSettings {
                dark_mode,
                minimize_to_tray,
                keep_awake_while_running,
                show_running_indicator,
            }
        }
        Some(_) => {
            return Err(StorageError::Corrupt {
                detail: "'settings' must be an object".to_string(),
            });
        }
    };

    let mut store = ProfileStore::from_parts(schema_version, active_id, profiles)
        .map_err(StorageError::InvalidStore)?;
    store.settings = settings;
    Ok(store)
}

#[derive(Debug, Clone)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(i64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_object(&self) -> Result<&[(String, JsonValue)], StorageError> {
        match self {
            JsonValue::Object(entries) => Ok(entries),
            _ => Err(StorageError::Corrupt {
                detail: "expected JSON object".to_string(),
            }),
        }
    }

    fn as_str(&self) -> Result<&str, StorageError> {
        match self {
            JsonValue::String(s) => Ok(s),
            _ => Err(StorageError::Corrupt {
                detail: "expected JSON string".to_string(),
            }),
        }
    }
}

fn get_field<'a>(obj: &'a [(String, JsonValue)], key: &str) -> Result<&'a JsonValue, StorageError> {
    obj.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .ok_or_else(|| StorageError::Corrupt {
            detail: format!("missing required field '{key}'"),
        })
}

fn get_string(obj: &[(String, JsonValue)], key: &str) -> Result<String, StorageError> {
    Ok(get_field(obj, key)?.as_str()?.to_string())
}

fn get_bool(obj: &[(String, JsonValue)], key: &str) -> Result<bool, StorageError> {
    match get_field(obj, key)? {
        JsonValue::Bool(b) => Ok(*b),
        _ => Err(StorageError::Corrupt {
            detail: format!("field '{key}' must be a boolean"),
        }),
    }
}

fn get_u64(obj: &[(String, JsonValue)], key: &str) -> Result<u64, StorageError> {
    match get_field(obj, key)? {
        JsonValue::Number(n) if *n >= 0 => Ok(*n as u64),
        _ => Err(StorageError::Corrupt {
            detail: format!("field '{key}' must be a non-negative integer"),
        }),
    }
}

fn get_i32(obj: &[(String, JsonValue)], key: &str) -> Result<i32, StorageError> {
    match get_field(obj, key)? {
        JsonValue::Number(n) => i32::try_from(*n).map_err(|_| StorageError::Corrupt {
            detail: format!("field '{key}' out of i32 range"),
        }),
        _ => Err(StorageError::Corrupt {
            detail: format!("field '{key}' must be an integer"),
        }),
    }
}

fn get_array<'a>(
    obj: &'a [(String, JsonValue)],
    key: &str,
) -> Result<&'a [JsonValue], StorageError> {
    match get_field(obj, key)? {
        JsonValue::Array(items) => Ok(items),
        _ => Err(StorageError::Corrupt {
            detail: format!("field '{key}' must be an array"),
        }),
    }
}

/// Serializes a [`TargetWindowRule`] to JSON, including `stop_on_close`.
pub fn serialize_target_rule_json(rule: &crate::display::TargetWindowRule) -> String {
    let mut out = String::from("{");
    if let Some(title) = rule.title_contains.as_deref() {
        out.push_str("\"title_contains\": ");
        write_json_string(&mut out, title);
        out.push_str(", ");
    }
    if let Some(proc_name) = rule.process_name.as_deref() {
        out.push_str("\"process_name\": ");
        write_json_string(&mut out, proc_name);
        out.push_str(", ");
    }
    out.push_str("\"on_focus_loss\": ");
    let policy = match rule.on_focus_loss {
        crate::display::FocusLossPolicy::Skip => "skip",
        crate::display::FocusLossPolicy::Pause => "pause",
        crate::display::FocusLossPolicy::Stop => "stop",
    };
    write_json_string(&mut out, policy);
    out.push_str(", \"stop_on_close\": ");
    out.push_str(if rule.stop_on_close { "true" } else { "false" });
    out.push('}');
    out
}

/// Strictly parses a [`TargetWindowRule`] from JSON.
///
/// Legacy payloads missing `"stop_on_close"` default cleanly to `false`.
pub fn parse_target_rule_json(
    input: &str,
) -> Result<crate::display::TargetWindowRule, StorageError> {
    let mut parser = JsonParser::new(input);
    let value = parser.parse_value()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(StorageError::Corrupt {
            detail: "trailing data after target window rule JSON".to_string(),
        });
    }
    let obj = value.as_object()?;
    parse_target_rule_object(obj)
}

fn parse_target_rule_object(
    obj: &[(String, JsonValue)],
) -> Result<crate::display::TargetWindowRule, StorageError> {
    let opt_str = |key: &str| -> Result<Option<String>, StorageError> {
        match obj.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
            None | Some(JsonValue::Null) => Ok(None),
            Some(v) => Ok(Some(v.as_str()?.to_string())),
        }
    };
    let title_contains = opt_str("title_contains")?;
    let process_name = opt_str("process_name")?;
    let on_focus_loss = match obj
        .iter()
        .find(|(k, _)| k == "on_focus_loss")
        .map(|(_, v)| v)
    {
        None | Some(JsonValue::Null) => crate::display::FocusLossPolicy::Skip,
        Some(v) => match v.as_str()? {
            "skip" => crate::display::FocusLossPolicy::Skip,
            "pause" => crate::display::FocusLossPolicy::Pause,
            "stop" => crate::display::FocusLossPolicy::Stop,
            other => {
                return Err(StorageError::Corrupt {
                    detail: format!("unknown on_focus_loss policy '{other}'"),
                });
            }
        },
    };
    let stop_on_close = match obj
        .iter()
        .find(|(k, _)| k == "stop_on_close")
        .map(|(_, v)| v)
    {
        None | Some(JsonValue::Null) => false,
        Some(JsonValue::Bool(b)) => *b,
        Some(_) => {
            return Err(StorageError::Corrupt {
                detail: "field 'stop_on_close' must be a boolean".to_string(),
            });
        }
    };
    Ok(crate::display::TargetWindowRule {
        title_contains,
        process_name,
        on_focus_loss,
        stop_on_close,
    })
}

/// Serializes a [`SchedulePlan`] to JSON, supporting `custom_days` and optional `extra_times`.
pub fn serialize_schedule_plan_json(plan: &crate::scheduler::schedule::SchedulePlan) -> String {
    use crate::scheduler::schedule::ScheduleRecurrence;
    let mut out = String::from("{");
    out.push_str(&format!("\"enabled\": {}, ", plan.enabled));
    match plan.recurrence {
        ScheduleRecurrence::Daily {
            hour,
            minute,
            second,
        } => {
            out.push_str(&format!(
                "\"recurrence\": \"daily\", \"time\": \"{hour:02}:{minute:02}:{second:02}\""
            ));
        }
        ScheduleRecurrence::Weekdays {
            hour,
            minute,
            second,
        } => {
            out.push_str(&format!(
                "\"recurrence\": \"weekdays\", \"time\": \"{hour:02}:{minute:02}:{second:02}\""
            ));
        }
        ScheduleRecurrence::Once { at } => {
            out.push_str(&format!(
                "\"recurrence\": \"once\", \"date\": \"{:04}-{:02}-{:02}\", \"time\": \"{:02}:{:02}:{:02}\"",
                at.year, at.month, at.day, at.hour, at.minute, at.second
            ));
        }
        ScheduleRecurrence::CustomDays {
            hour,
            minute,
            second,
            weekday_mask,
        } => {
            out.push_str(&format!(
                "\"recurrence\": \"custom_days\", \"weekday_mask\": {weekday_mask}, \"time\": \"{hour:02}:{minute:02}:{second:02}\""
            ));
        }
    }
    if !plan.extra_times.is_empty() {
        out.push_str(", \"extra_times\": [");
        for (i, &(h, m, s)) in plan.extra_times.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("\"{h:02}:{m:02}:{s:02}\""));
        }
        out.push(']');
    }
    out.push('}');
    out
}

/// Strictly parses a [`SchedulePlan`] from JSON.
///
/// Legacy payloads missing `"extra_times"` default cleanly to an empty list.
pub fn parse_schedule_plan_json(
    input: &str,
) -> Result<crate::scheduler::schedule::SchedulePlan, StorageError> {
    use crate::scheduler::schedule::{
        LocalDateTime, SchedulePlan, ScheduleRecurrence, parse_schedule_times_list,
    };
    let mut parser = JsonParser::new(input);
    let value = parser.parse_value()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(StorageError::Corrupt {
            detail: "trailing data after schedule plan JSON".to_string(),
        });
    }
    let obj = value.as_object()?;
    let enabled = match obj.iter().find(|(k, _)| k == "enabled") {
        None => true,
        Some((_, JsonValue::Bool(b))) => *b,
        Some(_) => {
            return Err(StorageError::Corrupt {
                detail: "schedule field 'enabled' must be a boolean".to_string(),
            });
        }
    };
    let rec_str = get_string(obj, "recurrence")?;
    let time_str = get_string(obj, "time")?;
    let parsed_primary =
        parse_schedule_times_list(&time_str).map_err(|detail| StorageError::Corrupt { detail })?;
    let (hour, minute, second) = parsed_primary[0];

    let recurrence = match rec_str.as_str() {
        "daily" => ScheduleRecurrence::Daily {
            hour,
            minute,
            second,
        },
        "weekdays" => ScheduleRecurrence::Weekdays {
            hour,
            minute,
            second,
        },
        "once" => {
            let date_str = get_string(obj, "date")?;
            let (year, month, day) = crate::app::parse_schedule_date_ymd(&date_str)
                .map_err(|detail| StorageError::Corrupt { detail })?;
            let at = LocalDateTime::new(year, month, day, hour, minute, second).map_err(|e| {
                StorageError::Corrupt {
                    detail: e.to_string(),
                }
            })?;
            ScheduleRecurrence::Once { at }
        }
        "custom_days" => {
            let mask_u64 = get_u64(obj, "weekday_mask")?;
            if mask_u64 == 0 || mask_u64 > 0x7F {
                return Err(StorageError::Corrupt {
                    detail: "schedule field 'weekday_mask' must be in 1..=127".to_string(),
                });
            }
            ScheduleRecurrence::CustomDays {
                hour,
                minute,
                second,
                weekday_mask: mask_u64 as u8,
            }
        }
        other => {
            return Err(StorageError::Corrupt {
                detail: format!("unknown schedule recurrence '{other}'"),
            });
        }
    };

    let mut extra_times = Vec::new();
    if let Some((_, val)) = obj.iter().find(|(k, _)| k == "extra_times") {
        match val {
            JsonValue::Null => {}
            JsonValue::Array(arr) => {
                for item in arr {
                    let s = item.as_str()?;
                    let parsed = parse_schedule_times_list(s)
                        .map_err(|d| StorageError::Corrupt { detail: d })?;
                    extra_times.extend(parsed);
                }
                extra_times.sort_unstable();
                extra_times.dedup();
            }
            _ => {
                return Err(StorageError::Corrupt {
                    detail: "schedule field 'extra_times' must be an array".to_string(),
                });
            }
        }
    }

    Ok(SchedulePlan {
        recurrence,
        enabled,
        extra_times,
    })
}

/// Exports the complete [`ProfileStore`] (all profiles, hotkeys, target rules, and
/// [`AppSettings`]) as schema-versioned JSON.
pub fn export_full_config_json(store: &ProfileStore) -> String {
    serialize_store(store)
}

/// Strictly parses and validates a full [`ProfileStore`] backup JSON string
/// (enforces `MAX_JSON_DEPTH`, schema version, and all action/profile constraints).
pub fn import_full_config_json(raw: &str) -> Result<ProfileStore, StorageError> {
    parse_store(raw)
}

/// Exports a single [`Profile`] as a schema-versioned JSON string compatible with
/// [`import_profile_json`].
pub fn export_profile_json(profile: &Profile) -> String {
    let store = ProfileStore {
        schema_version: CURRENT_SCHEMA_VERSION,
        active_profile_id: profile.id.clone(),
        profiles: vec![profile.clone()],
        next_id_seq: 2,
        settings: crate::profiles::AppSettings::default(),
    };
    serialize_store(&store)
}

/// Strictly parses and validates a single exported [`Profile`] JSON string.
///
/// Rejects malformed JSON, excessive nesting (`> MAX_JSON_DEPTH`), newer unsupported
/// `schema_version`, empty profile lists, and invalid actions.
pub fn import_profile_json(input: &str) -> Result<Profile, StorageError> {
    let store = parse_store(input)?;
    let profile = store.active_profile().clone();
    Ok(profile)
}

/// Writes an exported profile JSON string to `path`.
pub fn export_profile_to_path(path: &Path, profile: &Profile) -> Result<(), StorageError> {
    let json = export_profile_json(profile);
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::write(path, json.as_bytes()).map_err(|e| StorageError::NotWritable {
        dir,
        mode: StorageMode::Portable,
        detail: e.to_string(),
    })
}

/// Reads and strictly validates an exported profile JSON file from `path`.
pub fn import_profile_from_path(path: &Path) -> Result<Profile, StorageError> {
    let content = fs::read_to_string(path).map_err(|e| StorageError::Corrupt {
        detail: format!("could not read '{}': {e}", path.display()),
    })?;
    import_profile_json(&content)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), StorageError> {
        match self.next() {
            Some(b) if b == expected => Ok(()),
            _ => Err(StorageError::Corrupt {
                detail: format!("expected '{}' at offset {}", expected as char, self.pos),
            }),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, StorageError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => Ok(JsonValue::String(self.parse_string()?)),
            Some(b't') => {
                self.expect_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.expect_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.expect_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b'-' | b'0'..=b'9') => Ok(JsonValue::Number(self.parse_i64()?)),
            _ => Err(StorageError::Corrupt {
                detail: format!("unexpected token at offset {}", self.pos),
            }),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), StorageError> {
        for &b in lit {
            self.expect_byte(b)?;
        }
        Ok(())
    }

    fn parse_object(&mut self) -> Result<JsonValue, StorageError> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err(StorageError::Corrupt {
                detail: format!("JSON nesting depth exceeds maximum of {MAX_JSON_DEPTH}"),
            });
        }
        self.expect_byte(b'{')?;
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b'}') => {
                    self.depth -= 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => {
                    return Err(StorageError::Corrupt {
                        detail: format!("expected ',' or '}}' at offset {}", self.pos),
                    });
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, StorageError> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err(StorageError::Corrupt {
                detail: format!("JSON nesting depth exceeds maximum of {MAX_JSON_DEPTH}"),
            });
        }
        self.expect_byte(b'[')?;
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b']') => {
                    self.depth -= 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(StorageError::Corrupt {
                        detail: format!("expected ',' or ']' at offset {}", self.pos),
                    });
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, StorageError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(b) = self.next() {
            match b {
                b'"' => return Ok(out),
                b'\\' => match self.next() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\x08'),
                    Some(b'f') => out.push('\x0C'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => {
                        let mut code = 0u32;
                        for _ in 0..4 {
                            let h = self.next().ok_or_else(|| StorageError::Corrupt {
                                detail: "truncated \\u escape".to_string(),
                            })?;
                            let digit =
                                (h as char)
                                    .to_digit(16)
                                    .ok_or_else(|| StorageError::Corrupt {
                                        detail: "invalid hex digit in \\u escape".to_string(),
                                    })?;
                            code = (code << 4) | digit;
                        }
                        let ch = char::from_u32(code).ok_or_else(|| StorageError::Corrupt {
                            detail: "invalid Unicode scalar in \\u escape".to_string(),
                        })?;
                        out.push(ch);
                    }
                    _ => {
                        return Err(StorageError::Corrupt {
                            detail: "invalid escape sequence".to_string(),
                        });
                    }
                },
                other if other < 0x80 => out.push(other as char),
                first => {
                    // Decode UTF-8 multi-byte character directly from source slice.
                    let start = self.pos - 1;
                    let width = match first {
                        0xC0..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        0xF0..=0xF7 => 4,
                        _ => {
                            return Err(StorageError::Corrupt {
                                detail: "invalid UTF-8 byte in JSON string".to_string(),
                            });
                        }
                    };
                    let end = start + width;
                    let slice =
                        self.bytes
                            .get(start..end)
                            .ok_or_else(|| StorageError::Corrupt {
                                detail: "truncated UTF-8 sequence".to_string(),
                            })?;
                    let s = std::str::from_utf8(slice).map_err(|_| StorageError::Corrupt {
                        detail: "invalid UTF-8 sequence".to_string(),
                    })?;
                    out.push_str(s);
                    self.pos = end;
                }
            }
        }
        Err(StorageError::Corrupt {
            detail: "unterminated JSON string".to_string(),
        })
    }

    fn parse_i64(&mut self) -> Result<i64, StorageError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(StorageError::Corrupt {
                detail: format!("expected digits at offset {}", self.pos),
            });
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| {
            StorageError::Corrupt {
                detail: "invalid number encoding".to_string(),
            }
        })?;
        s.parse::<i64>().map_err(|_| StorageError::Corrupt {
            detail: format!("invalid integer '{s}'"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("otto_p64_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn portable_flag_controls_storage_mode() {
        let exe_dir = unique_temp_dir("mode_exe");
        let local_app = unique_temp_dir("mode_local");

        let default_loc = resolve_storage_location(&exe_dir, Some(&local_app)).unwrap();
        assert_eq!(default_loc.mode, StorageMode::Default);
        assert_eq!(
            default_loc.config_path,
            local_app.join("Otto").join("config.json")
        );

        assert_eq!(
            resolve_storage_location(&exe_dir, None).unwrap_err(),
            StorageError::MissingLocalAppData
        );

        fs::write(exe_dir.join("portable.flag"), b"").unwrap();
        let portable_loc = resolve_storage_location(&exe_dir, Some(&local_app)).unwrap();
        assert_eq!(portable_loc.mode, StorageMode::Portable);
        assert_eq!(portable_loc.config_path, exe_dir.join("config.json"));

        let _ = fs::remove_dir_all(&exe_dir);
        let _ = fs::remove_dir_all(&local_app);
    }

    #[test]
    fn json_round_trip_preserves_escapes_modifiers_and_holds() {
        let mut store = ProfileStore::default_store();
        let id = store
            .create_profile(
                "Game \"A\" \\ B",
                vec![
                    EditableAction::keyboard(
                        false,
                        KeyChord::new(&[Modifier::RightCtrl, Modifier::LeftShift], Key::S).unwrap(),
                        Duration::from_millis(2500),
                        Duration::from_millis(125),
                    ),
                    EditableAction::keyboard(
                        true,
                        KeyChord::modifier(Modifier::LeftAlt),
                        Duration::from_millis(500),
                        Duration::from_millis(50),
                    ),
                ],
            )
            .unwrap();
        store.select_profile(&id).unwrap();
        ensure_unique_action_ids(&mut store.active_profile_mut().actions);

        let json = serialize_store(&store);
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);
    }

    #[test]
    fn save_atomic_replaces_cleanly_without_leftover_temp() {
        let dir = unique_temp_dir("atomic");
        let loc = StorageLocation {
            mode: StorageMode::Portable,
            dir: dir.clone(),
            config_path: dir.join(CONFIG_FILE_NAME),
        };

        let mut store = ProfileStore::default_store();
        save_atomic(&loc, &store).unwrap();
        assert!(loc.config_path.exists());
        assert!(!dir.join(TEMP_FILE_NAME).exists());

        store.create_profile("Second", vec![]).unwrap();
        save_atomic(&loc, &store).unwrap();
        assert!(!dir.join(TEMP_FILE_NAME).exists());

        match load_store(&loc) {
            LoadOutcome::Loaded { store: loaded } => assert_eq!(loaded, store),
            other => panic!("expected Loaded, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_missing_and_newer_schema_load_behaviors() {
        let dir = unique_temp_dir("load");
        let loc = StorageLocation {
            mode: StorageMode::Portable,
            dir: dir.clone(),
            config_path: dir.join(CONFIG_FILE_NAME),
        };

        // Missing -> DefaultLoaded
        assert!(matches!(
            load_store(&loc),
            LoadOutcome::DefaultLoaded { warning: None, .. }
        ));

        // Newer schema -> ReadOnlyUnsupportedVersion, file untouched
        let future_json =
            r#"{"schema_version": 99, "active_profile_id": "default", "profiles": []}"#;
        fs::write(&loc.config_path, future_json).unwrap();
        assert!(matches!(
            load_store(&loc),
            LoadOutcome::ReadOnlyUnsupportedVersion { found: 99, .. }
        ));
        assert!(loc.config_path.exists());
        assert_eq!(fs::read_to_string(&loc.config_path).unwrap(), future_json);

        // Corrupt JSON -> renamed to config.json.bad-* + defaults loaded
        fs::write(&loc.config_path, "{broken json").unwrap();
        match load_store(&loc) {
            LoadOutcome::RecoveredFromCorruption {
                backup_path,
                warning,
                ..
            } => {
                assert!(!warning.is_empty());
                let bp = backup_path.expect("expected corrupt backup file");
                assert!(bp.exists());
                assert!(!loc.config_path.exists());
            }
            other => panic!("expected RecoveredFromCorruption, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deeply_nested_json_rejected_without_stack_overflow() {
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        let err = parse_store(&deep).unwrap_err();
        assert!(matches!(err, StorageError::Corrupt { .. }));
        assert!(err.to_string().contains("depth"));
    }

    #[test]
    fn export_and_import_profile_round_trip_and_rejections() {
        let mut profile = Profile {
            id: ProfileId("export-1".to_string()),
            name: "Exported Profile".to_string(),
            actions: vec![EditableAction::keyboard(
                false,
                KeyChord::new(&[Modifier::RightCtrl, Modifier::LeftAlt], Key::K).unwrap(),
                Duration::from_millis(1250),
                Duration::from_millis(75),
            )],
            hotkey: None,
            target_rule: None,
        };
        ensure_unique_action_ids(&mut profile.actions);

        let json = export_profile_json(&profile);
        let imported = import_profile_json(&json).unwrap();
        assert_eq!(imported.name, profile.name);
        assert_eq!(imported.actions, profile.actions);

        // Corrupt JSON rejected.
        assert!(matches!(
            import_profile_json("{bad"),
            Err(StorageError::Corrupt { .. })
        ));
        // Newer schema rejected.
        assert!(matches!(
            import_profile_json(
                r#"{"schema_version": 99, "active_profile_id": "x", "profiles": []}"#
            ),
            Err(StorageError::UnsupportedSchemaVersion { found: 99, .. })
        ));
        // Invalid zero-interval action rejected.
        let bad_action = r#"{"schema_version":1,"active_profile_id":"x","profiles":[{"id":"x","name":"Bad","actions":[{"enabled":true,"key":"A","modifiers":[],"interval_ms":0,"hold_ms":0}]}]}"#;
        assert!(matches!(
            import_profile_json(bad_action),
            Err(StorageError::InvalidStore(_))
        ));

        // File-based export/import round-trip in temp dir.
        let dir = unique_temp_dir("export_import");
        let path = dir.join("profile.json");
        export_profile_to_path(&path, &profile).unwrap();
        let from_file = import_profile_from_path(&path).unwrap();
        assert_eq!(from_file.actions, profile.actions);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_round_trip_mixed_keyboard_mouse_and_legacy_without_type() {
        let mut store = ProfileStore::default_store();
        let id = store
            .create_profile(
                "Mixed Actions",
                vec![
                    EditableAction::keyboard(
                        true,
                        KeyChord::key(Key::Space),
                        Duration::from_secs(2),
                        Duration::ZERO,
                    ),
                    EditableAction::mouse(
                        true,
                        MouseButton::Left,
                        MousePosition::Fixed { x: -500, y: 300 },
                        true,
                        Duration::from_secs(5),
                        Duration::from_millis(120),
                    ),
                    EditableAction::mouse(
                        false,
                        MouseButton::Middle,
                        MousePosition::Current,
                        false,
                        Duration::from_secs(10),
                        Duration::ZERO,
                    ),
                    EditableAction::mouse(
                        true,
                        MouseButton::X1,
                        MousePosition::Current,
                        false,
                        Duration::from_secs(3),
                        Duration::ZERO,
                    ),
                    EditableAction::mouse(
                        true,
                        MouseButton::X2,
                        MousePosition::Fixed { x: 10, y: 20 },
                        false,
                        Duration::from_secs(4),
                        Duration::ZERO,
                    ),
                    EditableAction::mouse(
                        true,
                        MouseButton::Left,
                        MousePosition::Relative { dx: 0, dy: 40 },
                        false,
                        Duration::from_secs(1),
                        Duration::ZERO,
                    ),
                    EditableAction::keyboard(
                        true,
                        KeyChord::key(Key::Enter),
                        Duration::ZERO,
                        Duration::ZERO,
                    )
                    .with_trigger(ActionTrigger::After {
                        target_index: 0,
                        delay: Duration::from_millis(150),
                    }),
                    EditableAction::keyboard(
                        true,
                        KeyChord::key(Key::Tab),
                        Duration::ZERO,
                        Duration::ZERO,
                    )
                    .with_trigger(ActionTrigger::Before {
                        target_index: 0,
                        delay: Duration::from_millis(50),
                    }),
                    EditableAction::keyboard(
                        false,
                        KeyChord::key(Key::C),
                        Duration::ZERO,
                        Duration::ZERO,
                    )
                    .with_trigger(ActionTrigger::Broken {
                        deleted_target_1based: 2,
                    }),
                    EditableAction::scroll(true, true, -120, Duration::from_secs(2)),
                    EditableAction::scroll(false, false, 240, Duration::from_secs(3)),
                    EditableAction::mouse_multi(
                        true,
                        MouseButton::Left,
                        MousePosition::Fixed { x: 10, y: 20 },
                        false,
                        3,
                        Duration::from_millis(75),
                        Duration::from_secs(2),
                        Duration::ZERO,
                    ),
                    EditableAction::mouse_move(
                        true,
                        MousePosition::Fixed { x: 50, y: 60 },
                        Duration::from_secs(1),
                    ),
                    EditableAction::type_text(true, "hello \"world\" 🎉", Duration::from_secs(2)),
                ],
            )
            .unwrap();
        store.select_profile(&id).unwrap();

        let json = serialize_store(&store);
        assert!(json.contains("\"type\": \"keyboard\""));
        assert!(json.contains("\"type\": \"mouse\""));
        assert!(json.contains("\"x\": -500"));
        assert!(json.contains("\"position\": \"current\""));

        ensure_unique_action_ids(&mut store.active_profile_mut().actions);
        let json = serialize_store(&store);
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);

        // Legacy keyboard JSON without "type" field parses as Keyboard and migrates ActionId.
        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[{"enabled":true,"key":"Space","modifiers":[],"interval_ms":1000,"hold_ms":0}]}]}"#;
        let legacy_parsed = parse_store(legacy).unwrap();
        let mut expected_legacy = vec![EditableAction::keyboard(
            true,
            KeyChord::key(Key::Space),
            Duration::from_secs(1),
            Duration::ZERO,
        )];
        ensure_unique_action_ids(&mut expected_legacy);
        assert_eq!(legacy_parsed.active_profile().actions, expected_legacy);
    }

    #[test]
    fn load_store_recovers_lingering_bak_when_config_missing() {
        let dir = unique_temp_dir("bak_recovery");
        let loc = StorageLocation {
            mode: StorageMode::Portable,
            dir: dir.clone(),
            config_path: dir.join(CONFIG_FILE_NAME),
        };
        let mut store = ProfileStore::default_store();
        store.create_profile("Saved Profile", vec![]).unwrap();
        let json = serialize_store(&store);
        fs::write(dir.join(BACKUP_FILE_NAME), json.as_bytes()).unwrap();
        assert!(!loc.config_path.exists());

        match load_store(&loc) {
            LoadOutcome::Loaded { store: recovered } => {
                assert_eq!(recovered, store);
                assert!(loc.config_path.exists());
            }
            other => panic!("expected Loaded from backup, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn action_name_round_trips_and_missing_defaults_to_none() {
        let mut store = ProfileStore::default_store();
        store.active_profile_mut().actions = vec![
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Space),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_name(Some("Jump".to_string())),
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Enter),
                Duration::from_secs(2),
                Duration::ZERO,
            ),
        ];

        ensure_unique_action_ids(&mut store.active_profile_mut().actions);
        let json = serialize_store(&store);
        assert!(json.contains("\"name\": \"Jump\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);
        assert_eq!(
            parsed.active_profile().actions[0].name.as_deref(),
            Some("Jump")
        );
        assert_eq!(parsed.active_profile().actions[1].name, None);
    }

    #[test]
    fn mouse_drag_round_trips_fixed_and_relative_in_storage_json() {
        let mut store = ProfileStore::default_store();
        store.active_profile_mut().actions = vec![
            EditableAction::mouse_drag(
                true,
                MouseButton::Left,
                MousePosition::Fixed { x: 100, y: 200 },
                MousePosition::Fixed { x: 400, y: 250 },
                350,
                15,
                true,
                Duration::from_secs(2),
            ),
            EditableAction::mouse_drag(
                false,
                MouseButton::Right,
                MousePosition::Current,
                MousePosition::Relative { dx: 120, dy: -40 },
                200,
                10,
                false,
                Duration::from_secs(5),
            ),
        ];

        ensure_unique_action_ids(&mut store.active_profile_mut().actions);
        let json = serialize_store(&store);
        assert!(json.contains("\"type\": \"mouse_drag\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);
    }

    #[test]
    fn keyboard_key_mode_round_trips_tap_down_up_and_defaults_missing() {
        let mut store = ProfileStore::default_store();
        store.active_profile_mut().actions = vec![
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Space),
                Duration::from_secs(1),
                Duration::from_millis(50),
            ),
            EditableAction::key_down(true, KeyChord::key(Key::A), Duration::from_secs(2)),
            EditableAction::key_up(true, KeyChord::key(Key::A), Duration::from_secs(2)),
        ];
        ensure_unique_action_ids(&mut store.active_profile_mut().actions);
        let json = serialize_store(&store);
        assert!(json.contains("\"key_mode\": \"down\""));
        assert!(json.contains("\"key_mode\": \"up\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);

        // Missing key_mode in legacy v1 config defaults to Tap.
        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[{"enabled":true,"type":"keyboard","key":"Space","modifiers":[],"interval_ms":1000,"hold_ms":0}]}]}"#;
        let legacy_parsed = parse_store(legacy).unwrap();
        assert!(matches!(
            legacy_parsed.active_profile().actions[0].kind,
            EditableActionKind::Keyboard { .. }
        ));
    }

    #[test]
    fn additional_triggers_round_trip_and_reject_out_of_range() {
        let mut store = ProfileStore::default_store();
        store.active_profile_mut().actions = vec![
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::A),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_trigger(ActionTrigger::OnStart),
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::B),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_trigger(ActionTrigger::AfterElapsed { elapsed_ms: 5_000 }),
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::C),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_trigger(ActionTrigger::OnCompletion),
        ];

        ensure_unique_action_ids(&mut store.active_profile_mut().actions);
        let json = serialize_store(&store);
        assert!(json.contains("\"kind\": \"on_start\""));
        assert!(json.contains("\"kind\": \"after_elapsed\""));
        assert!(json.contains("\"kind\": \"on_completion\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed, store);

        // Zero or > 24h elapsed_ms rejected.
        let zero = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[{"enabled":true,"type":"keyboard","key":"A","modifiers":[],"interval_ms":1000,"hold_ms":0,"trigger":{"kind":"after_elapsed","elapsed_ms":0}}]}]}"#;
        assert!(parse_store(zero).is_err());
        let too_big = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[{"enabled":true,"type":"keyboard","key":"A","modifiers":[],"interval_ms":1000,"hold_ms":0,"trigger":{"kind":"after_elapsed","elapsed_ms":90000000}}]}]}"#;
        assert!(parse_store(too_big).is_err());
    }

    #[test]
    fn action_id_round_trips_and_legacy_missing_ids_migrate() {
        let mut store = ProfileStore::default_store();
        store.active_profile_mut().actions = vec![
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Space),
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .with_id(ActionId("custom-1".to_string())),
            EditableAction::keyboard(
                true,
                KeyChord::key(Key::Enter),
                Duration::from_secs(2),
                Duration::ZERO,
            )
            .with_id(ActionId("custom-2".to_string())),
        ];
        let json = serialize_store(&store);
        assert!(json.contains("\"id\": \"custom-1\""));
        assert!(json.contains("\"id\": \"custom-2\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed.active_profile().actions[0].id.as_str(), "custom-1");
        assert_eq!(parsed.active_profile().actions[1].id.as_str(), "custom-2");

        // Legacy JSON missing "id" migrates deterministically to unique IDs.
        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[{"enabled":true,"type":"keyboard","key":"A","modifiers":[],"interval_ms":1000,"hold_ms":0},{"enabled":true,"type":"keyboard","key":"B","modifiers":[],"interval_ms":1000,"hold_ms":0}]}]}"#;
        let migrated = parse_store(legacy).unwrap();
        let id0 = &migrated.active_profile().actions[0].id;
        let id1 = &migrated.active_profile().actions[1].id;
        assert_eq!(id0.as_str(), "action-1");
        assert_eq!(id1.as_str(), "action-2");
        assert_ne!(id0, id1);
    }

    #[test]
    fn app_settings_defaults_round_trip_and_legacy_missing() {
        assert_eq!(
            AppSettings::default(),
            AppSettings {
                dark_mode: true,
                minimize_to_tray: true,
                keep_awake_while_running: false,
                show_running_indicator: false,
            }
        );

        let mut store = ProfileStore::default_store();
        store.settings = AppSettings {
            dark_mode: false,
            minimize_to_tray: false,
            keep_awake_while_running: true,
            show_running_indicator: true,
        };
        let json = serialize_store(&store);
        assert!(json.contains("\"theme\": \"light\""));
        assert!(json.contains("\"minimize_to_tray\": false"));
        assert!(json.contains("\"keep_awake_while_running\": true"));
        assert!(json.contains("\"show_running_indicator\": true"));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed.settings, store.settings);

        let mut store_off = ProfileStore::default_store();
        store_off.settings.keep_awake_while_running = false;
        store_off.settings.show_running_indicator = false;
        let json_off = serialize_store(&store_off);
        assert!(json_off.contains("\"keep_awake_while_running\": false"));
        assert!(json_off.contains("\"show_running_indicator\": false"));
        let parsed_off = parse_store(&json_off).unwrap();
        assert!(!parsed_off.settings.keep_awake_while_running);
        assert!(!parsed_off.settings.show_running_indicator);

        // Legacy config missing "settings" defaults cleanly to dark + minimize_to_tray + keep_awake=false + indicator=false.
        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[]}]}"#;
        let legacy_parsed = parse_store(legacy).unwrap();
        assert_eq!(legacy_parsed.settings, AppSettings::default());
        assert!(!legacy_parsed.settings.keep_awake_while_running);
        assert!(!legacy_parsed.settings.show_running_indicator);
    }

    #[test]
    fn full_config_export_import_round_trip_and_rejections() {
        let mut store = ProfileStore::default_store();
        store.settings = AppSettings {
            dark_mode: false,
            minimize_to_tray: false,
            keep_awake_while_running: true,
            show_running_indicator: true,
        };
        let p2 = store.create_profile("Work", Vec::new()).unwrap();
        let hk = crate::hotkeys::conflict::HotkeyBinding {
            role: crate::hotkeys::conflict::ControlHotkeyRole::Toggle,
            key: Key::F7,
            modifiers: crate::hotkeys::conflict::HotkeyModifiers::NONE,
        };
        store.set_profile_hotkey(&p2, Some(hk), &[]).unwrap();
        store.profiles[1].target_rule = Some(crate::display::TargetWindowRule {
            title_contains: Some("Docs".to_string()),
            process_name: Some("chrome.exe".to_string()),
            on_focus_loss: crate::display::FocusLossPolicy::Pause,
            stop_on_close: true,
        });

        let json = export_full_config_json(&store);
        let parsed = import_full_config_json(&json).unwrap();
        assert_eq!(parsed.settings, store.settings);
        assert_eq!(parsed.profiles.len(), 2);
        assert_eq!(parsed.profiles[1].hotkey, Some(hk));
        assert_eq!(
            parsed.profiles[1].target_rule,
            store.profiles[1].target_rule
        );
        assert_eq!(
            parsed.profiles[0].actions[0].id,
            store.profiles[0].actions[0].id
        );

        // Reject malformed JSON and unsupported future schema versions.
        assert!(import_full_config_json("{not json").is_err());
        let future = r#"{"schema_version":999,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[]}]}"#;
        assert!(matches!(
            import_full_config_json(future),
            Err(StorageError::UnsupportedSchemaVersion { .. })
        ));
    }

    #[test]
    fn save_atomic_rotates_three_rolling_backups() {
        let dir = std::env::temp_dir().join(format!(
            "otto_rolling_bak_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let loc = StorageLocation {
            mode: StorageMode::Portable,
            config_path: dir.join(CONFIG_FILE_NAME),
            dir: dir.clone(),
        };

        let mut store = ProfileStore::default_store();
        for name in ["v1", "v2", "v3", "v4"] {
            store.profiles[0].name = name.to_string();
            save_atomic(&loc, &store).unwrap();
        }

        assert!(loc.config_path.exists());
        assert!(dir.join(BACKUP_FILE_NAME).exists());
        assert!(dir.join(format!("{BACKUP_FILE_NAME}.1")).exists());
        assert!(dir.join(format!("{BACKUP_FILE_NAME}.2")).exists());
        assert!(!dir.join(format!("{BACKUP_FILE_NAME}.3")).exists());

        assert_eq!(
            parse_store(&fs::read_to_string(&loc.config_path).unwrap())
                .unwrap()
                .profiles[0]
                .name,
            "v4"
        );
        assert_eq!(
            parse_store(&fs::read_to_string(dir.join(BACKUP_FILE_NAME)).unwrap())
                .unwrap()
                .profiles[0]
                .name,
            "v3"
        );
        assert_eq!(
            parse_store(&fs::read_to_string(dir.join(format!("{BACKUP_FILE_NAME}.1"))).unwrap())
                .unwrap()
                .profiles[0]
                .name,
            "v2"
        );
        assert_eq!(
            parse_store(&fs::read_to_string(dir.join(format!("{BACKUP_FILE_NAME}.2"))).unwrap())
                .unwrap()
                .profiles[0]
                .name,
            "v1"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn target_rule_stop_on_close_round_trip_and_legacy_default() {
        let rule = crate::display::TargetWindowRule {
            title_contains: Some("Untitled".to_string()),
            process_name: Some("notepad.exe".to_string()),
            on_focus_loss: crate::display::FocusLossPolicy::Pause,
            stop_on_close: true,
        };
        let json = serialize_target_rule_json(&rule);
        assert!(json.contains("\"stop_on_close\": true"));
        assert_eq!(parse_target_rule_json(&json).unwrap(), rule);

        let rule_false = crate::display::TargetWindowRule {
            stop_on_close: false,
            ..rule.clone()
        };
        let json_false = serialize_target_rule_json(&rule_false);
        assert!(json_false.contains("\"stop_on_close\": false"));
        assert_eq!(parse_target_rule_json(&json_false).unwrap(), rule_false);

        // Legacy payload without `stop_on_close` defaults cleanly to `false`.
        let legacy = r#"{"process_name":"notepad.exe","on_focus_loss":"skip"}"#;
        let parsed = parse_target_rule_json(legacy).unwrap();
        assert!(!parsed.stop_on_close);
        assert_eq!(parsed.process_name.as_deref(), Some("notepad.exe"));
        assert_eq!(parsed.on_focus_loss, crate::display::FocusLossPolicy::Skip);
    }

    #[test]
    fn profile_hotkey_round_trip_and_legacy_missing() {
        let mut store = ProfileStore::default_store();
        let hk = crate::hotkeys::conflict::HotkeyBinding {
            role: crate::hotkeys::conflict::ControlHotkeyRole::Toggle,
            key: Key::F6,
            modifiers: crate::hotkeys::conflict::HotkeyModifiers {
                ctrl: true,
                alt: false,
                shift: true,
                win: false,
            },
        };
        store.profiles[0].hotkey = Some(hk);
        let json = serialize_store(&store);
        assert!(json.contains("\"hotkey\""));
        assert!(json.contains("\"F6\""));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed.profiles[0].hotkey, Some(hk));

        // None omits hotkey field.
        let mut store_none = ProfileStore::default_store();
        store_none.profiles[0].hotkey = None;
        let json_none = serialize_store(&store_none);
        assert!(!json_none.contains("\"hotkey\""));
        assert_eq!(parse_store(&json_none).unwrap().profiles[0].hotkey, None);

        // Legacy payload missing "hotkey" defaults cleanly to None.
        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[]}]}"#;
        assert_eq!(parse_store(legacy).unwrap().profiles[0].hotkey, None);
    }

    #[test]
    fn profile_target_rule_round_trip_and_legacy_missing() {
        let rule = crate::display::TargetWindowRule {
            title_contains: Some("Editor".to_string()),
            process_name: Some("notepad.exe".to_string()),
            on_focus_loss: crate::display::FocusLossPolicy::Pause,
            stop_on_close: true,
        };
        let mut store = ProfileStore::default_store();
        store.profiles[0].target_rule = Some(rule.clone());
        let json = serialize_store(&store);
        assert!(json.contains("\"target_rule\""));
        assert!(json.contains("\"stop_on_close\": true"));
        let parsed = parse_store(&json).unwrap();
        assert_eq!(parsed.profiles[0].target_rule, Some(rule));

        let mut store_none = ProfileStore::default_store();
        store_none.profiles[0].target_rule = None;
        let json_none = serialize_store(&store_none);
        assert!(!json_none.contains("\"target_rule\""));
        assert_eq!(
            parse_store(&json_none).unwrap().profiles[0].target_rule,
            None
        );

        let legacy = r#"{"schema_version":1,"active_profile_id":"default","profiles":[{"id":"default","name":"Default","actions":[]}]}"#;
        assert_eq!(parse_store(legacy).unwrap().profiles[0].target_rule, None);
    }

    #[test]
    fn schedule_plan_custom_days_and_extra_times_round_trip() {
        use crate::scheduler::schedule::{SchedulePlan, ScheduleRecurrence, Weekday};
        let mask = Weekday::Mon.bit() | Weekday::Wed.bit() | Weekday::Fri.bit();
        let plan = SchedulePlan {
            recurrence: ScheduleRecurrence::CustomDays {
                hour: 9,
                minute: 0,
                second: 0,
                weekday_mask: mask,
            },
            enabled: true,
            extra_times: vec![(12, 30, 0), (17, 0, 0)],
        };
        let json = serialize_schedule_plan_json(&plan);
        assert!(json.contains("\"custom_days\""));
        assert!(json.contains("\"extra_times\""));
        assert_eq!(parse_schedule_plan_json(&json).unwrap(), plan);

        // Legacy payload without "extra_times" defaults cleanly to empty.
        let legacy = r#"{"enabled":true,"recurrence":"daily","time":"08:15:00"}"#;
        let parsed = parse_schedule_plan_json(legacy).unwrap();
        assert!(parsed.extra_times.is_empty());
        assert_eq!(
            parsed.recurrence,
            ScheduleRecurrence::Daily {
                hour: 8,
                minute: 15,
                second: 0
            }
        );
    }
}
