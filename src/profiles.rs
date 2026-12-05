use crate::model::{ConnectionState, DisplayId, DisplayState, Mode, MonitorAction, TargetRef};
use crate::operations::ProfilePlan;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use thiserror::Error;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub target: Option<TargetRef>,
    /// Legacy display label retained for import/export and human review.
    #[serde(default)]
    pub monitor_name: Option<String>,
    /// Legacy `\\.\DISPLAYn` adapter name. It is never used as a silent fallback.
    #[serde(default)]
    pub monitor_device: Option<String>,
    pub mode: Mode,
    /// Retained in the on-disk shape so the legacy Python client can read
    /// profiles written by the native client during the migration.
    pub width: u32,
    pub height: u32,
    pub frequency: u32,
    pub bpp: u16,
    #[serde(default)]
    pub monitor_actions: BTreeMap<String, MonitorAction>,
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub updated: Option<String>,
}

impl Profile {
    pub fn action_for(&self, instance_id: &str) -> MonitorAction {
        self.monitor_actions
            .get(instance_id)
            .copied()
            .unwrap_or_default()
    }
    pub fn target_key(&self) -> Option<String> {
        self.target.as_ref().map(|t| t.id.key())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileStore {
    pub profiles: Vec<Profile>,
    pub migrated_from_legacy: bool,
    pub source_path: Option<PathBuf>,
}

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("cannot read profiles from {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("profiles file {path} is malformed: {source}")]
    Malformed {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("cannot write profiles to {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot encode profiles: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("invalid profile data: {0}")]
    Invalid(String),
}

/// A persisted collection. Failed writes leave the in-memory collection intact.
#[derive(Clone, Debug)]
pub struct ProfileRepository {
    path: PathBuf,
    store: ProfileStore,
}

impl ProfileRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ProfileError> {
        let path = path.as_ref().to_path_buf();
        let store = load_profiles(&path)?;
        Ok(Self { path, store })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.store.profiles
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.store.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn reload(&mut self) -> Result<(), ProfileError> {
        let store = load_profiles(&self.path)?;
        self.store = store;
        Ok(())
    }

    pub fn upsert(&mut self, mut profile: Profile) -> Result<(), ProfileError> {
        if profile.id.trim().is_empty() || profile.name.trim().is_empty() {
            return Err(ProfileError::Invalid(
                "profile ID and name are required".into(),
            ));
        }
        if self
            .store
            .profiles
            .iter()
            .filter(|entry| entry.id == profile.id)
            .count()
            > 1
        {
            return Err(ProfileError::Invalid(
                "profile ID is ambiguous; repair the source file first".into(),
            ));
        }
        // Keep the compatibility fields consistent with the authoritative mode.
        profile.width = profile.mode.width;
        profile.height = profile.mode.height;
        profile.frequency = profile.mode.refresh_millihz / 1_000;
        profile.bpp = profile.mode.bits_per_pixel;
        let mut next = self.store.clone();
        if let Some(existing) = next
            .profiles
            .iter_mut()
            .find(|entry| entry.id == profile.id)
        {
            *existing = profile;
        } else {
            next.profiles.push(profile);
        }
        save_profiles(&self.path, &next)?;
        next.migrated_from_legacy = false;
        self.store = next;
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<bool, ProfileError> {
        let mut next = self.store.clone();
        next.profiles.retain(|profile| profile.id != id);
        if next.profiles.len() == self.store.profiles.len() {
            return Ok(false);
        }
        save_profiles(&self.path, &next)?;
        next.migrated_from_legacy = false;
        self.store = next;
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FileShape {
    Array(Vec<RawProfile>),
    Object { profiles: Vec<RawProfile> },
}

#[derive(Deserialize)]
struct RawProfile {
    id: Option<String>,
    name: Option<String>,
    #[serde(default)]
    target: Option<TargetRef>,
    #[serde(default)]
    monitor_name: Option<String>,
    #[serde(default)]
    monitor_device: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    frequency: Option<u32>,
    bpp: Option<u16>,
    #[serde(default)]
    mode: Option<Mode>,
    #[serde(default)]
    monitor_actions: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    disable_monitors: Vec<String>,
    #[serde(default)]
    created: Option<String>,
    #[serde(default)]
    updated: Option<String>,
}

fn parse_action(value: &serde_json::Value) -> Option<MonitorAction> {
    match value.as_str()?.to_ascii_lowercase().as_str() {
        "none" | "no_change" | "no change" => Some(MonitorAction::None),
        "enable" | "enabled" | "on" => Some(MonitorAction::Enable),
        "disable" | "disabled" | "off" => Some(MonitorAction::Disable),
        _ => None,
    }
}

fn convert(raw: RawProfile, index: usize) -> Result<Profile, ProfileError> {
    let mut actions = BTreeMap::new();
    for (instance, value) in raw.monitor_actions {
        let action = parse_action(&value).ok_or_else(|| {
            ProfileError::Invalid(format!(
                "profile {index} has an unknown action for {instance}"
            ))
        })?;
        // An explicit No change overrides an older disable_monitors entry.
        actions.insert(instance, action);
    }
    for instance in raw.disable_monitors {
        actions.entry(instance).or_insert(MonitorAction::Disable);
    }
    let mode = raw.mode.unwrap_or_else(|| {
        Mode::new(
            raw.width.unwrap_or(0),
            raw.height.unwrap_or(0),
            raw.frequency.unwrap_or(0),
            raw.bpp.unwrap_or(32),
        )
    });
    let width = mode.width;
    let height = mode.height;
    let frequency = mode.refresh_millihz / 1_000;
    let bpp = mode.bits_per_pixel;
    Ok(Profile {
        id: raw.id.unwrap_or_else(|| format!("imported-{index}")),
        name: raw
            .name
            .unwrap_or_else(|| format!("Imported profile {index}")),
        target: raw.target,
        monitor_name: raw.monitor_name,
        monitor_device: raw.monitor_device,
        mode,
        width,
        height,
        frequency,
        bpp,
        monitor_actions: actions,
        created: raw.created,
        updated: raw.updated,
    })
}

/// Read profiles without ever replacing a malformed file. Legacy entries are
/// normalized in memory and marked so `save_profiles` can make a backup first.
pub fn load_profiles(path: impl AsRef<Path>) -> Result<ProfileStore, ProfileError> {
    let path = path.as_ref().to_path_buf();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(ProfileStore {
                source_path: Some(path),
                ..ProfileStore::default()
            });
        }
        Err(source) => return Err(ProfileError::Read { path, source }),
    };
    decode_profiles(&bytes, path)
}

fn decode_profiles(bytes: &[u8], path: PathBuf) -> Result<ProfileStore, ProfileError> {
    let shape: FileShape =
        serde_json::from_slice(bytes).map_err(|source| ProfileError::Malformed {
            path: path.clone(),
            source,
        })?;
    let raws = match shape {
        FileShape::Array(v) => v,
        FileShape::Object { profiles } => profiles,
    };
    let migrated = raws.iter().any(|r| r.target.is_none());
    Ok(ProfileStore {
        profiles: raws
            .into_iter()
            .enumerate()
            .map(|(i, r)| convert(r, i))
            .collect::<Result<Vec<_>, _>>()?,
        migrated_from_legacy: migrated,
        source_path: Some(path),
    })
}

/// Save normalized profiles atomically. When importing label-based profiles,
/// retain the exact original bytes as `<file>.legacy.bak` before replacing it.
pub fn save_profiles(path: impl AsRef<Path>, store: &ProfileStore) -> Result<(), ProfileError> {
    let path = path.as_ref().to_path_buf();
    // Re-read the destination even when the caller constructed a fresh store:
    // a failed load must never become permission to overwrite recovery data.
    let original = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(ProfileError::Read { path, source }),
    };
    let legacy = if let Some(bytes) = &original {
        decode_profiles(bytes, path.clone())?.migrated_from_legacy
    } else {
        false
    };
    let encoded = serde_json::to_vec_pretty(&store.profiles)?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|source| ProfileError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    if let Some(bytes) = original
        .as_ref()
        .filter(|_| legacy || store.migrated_from_legacy)
    {
        let mut backup_name = path.as_os_str().to_os_string();
        backup_name.push(".legacy.bak");
        let backup = PathBuf::from(backup_name);
        let staged = StagedFile::write(&backup, bytes).map_err(|source| ProfileError::Write {
            path: backup.clone(),
            source,
        })?;
        if let Err(source) = publish_file(&staged.path, &backup, false) {
            if source.kind() != io::ErrorKind::AlreadyExists {
                return Err(ProfileError::Write {
                    path: backup,
                    source,
                });
            }
        }
    }
    let staged = StagedFile::write(&path, &encoded).map_err(|source| ProfileError::Write {
        path: path.clone(),
        source,
    })?;
    publish_file(&staged.path, &path, original.is_some())
        .map_err(|source| ProfileError::Write { path, source })
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct StagedFile {
    path: PathBuf,
}

impl StagedFile {
    fn write(destination: &Path, bytes: &[u8]) -> io::Result<Self> {
        let parent = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = destination.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "profiles path has no file name",
            )
        })?;
        for _ in 0..100 {
            let mut temporary_name = name.to_os_string();
            temporary_name.push(format!(
                ".{}.{}.tmp",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let path = parent.join(temporary_name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let staged = Self { path };
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    drop(file);
                    return Ok(staged);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not reserve a unique profiles staging file",
        ))
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
fn publish_file(staged: &Path, destination: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut std::ffi::c_void,
            reserved: *mut std::ffi::c_void,
        ) -> i32;
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let encode = |path: &Path| -> io::Result<Vec<u16>> {
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "profiles path contains a NUL",
            ));
        }
        wide.push(0);
        Ok(wide)
    };
    let source = encode(staged)?;
    let target = encode(destination)?;
    // Both files are on the same volume. ReplaceFileW replaces an existing
    // destination atomically; MoveFileExW publishes a new file without a
    // replace flag, so an unexpectedly created destination is never clobbered.
    let success = unsafe {
        if replace {
            ReplaceFileW(
                target.as_ptr(),
                source.as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } else {
            MoveFileExW(source.as_ptr(), target.as_ptr(), 0x8) // MOVEFILE_WRITE_THROUGH
        }
    };
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish_file(staged: &Path, destination: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::rename(staged, destination)
    } else {
        // Atomic create-if-absent; unlike rename this cannot overwrite a backup.
        fs::hard_link(staged, destination)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TargetResolution {
    Resolved(DisplayId),
    Missing,
    Ambiguous(Vec<DisplayId>),
}

/// Resolve a saved profile only by explicit identity. Legacy fields are hints
/// and deliberately produce `Ambiguous` when they identify multiple targets.
pub fn resolve_target(profile: &Profile, displays: &[DisplayState]) -> TargetResolution {
    if let Some(target) = &profile.target {
        let matches = displays
            .iter()
            .filter(|d| d.id == target.id)
            .map(|d| d.id.clone())
            .collect::<Vec<_>>();
        return match matches.as_slice() {
            [] => TargetResolution::Missing,
            [one] => TargetResolution::Resolved(one.clone()),
            _ => TargetResolution::Ambiguous(matches),
        };
    }
    if profile.monitor_device.as_deref().is_none_or(str::is_empty)
        && profile.monitor_name.as_deref().is_none_or(str::is_empty)
    {
        return TargetResolution::Missing;
    }
    let mut matches = displays
        .iter()
        .filter(|d| {
            let device_matches = profile.monitor_device.as_deref().is_none_or(|x| {
                x == d.id.adapter.as_ref() || x == d.id.path.as_ref() || x == d.id.physical.as_ref()
            });
            device_matches
                && profile.monitor_name.as_deref().is_none_or(|x| x == d.name)
                && d.connection != ConnectionState::PhysicallyAbsent
        })
        .map(|d| d.id.clone())
        .collect::<Vec<_>>();
    matches.sort();
    match matches.as_slice() {
        [] => TargetResolution::Missing,
        [one] => TargetResolution::Resolved(one.clone()),
        _ => TargetResolution::Ambiguous(matches),
    }
}

/// Build a side-effect-free preview against one current display snapshot.
pub fn preview_profile(
    profile: &Profile,
    displays: &[DisplayState],
) -> Result<ProfilePlan, Vec<String>> {
    let mut errors = Vec::new();
    let target_id = match resolve_target(profile, displays) {
        TargetResolution::Resolved(id) => Some(id),
        TargetResolution::Missing => {
            errors.push("Saved display target is missing; choose an explicit target".into());
            None
        }
        TargetResolution::Ambiguous(_) => {
            errors.push("Saved display target is ambiguous; choose an explicit target".into());
            None
        }
    };
    let mut actions = BTreeMap::new();
    let mut action_instances = BTreeSet::new();
    for (instance, action) in &profile.monitor_actions {
        if instance.is_empty() || !action_instances.insert(instance.to_ascii_lowercase()) {
            errors.push(format!(
                "Monitor action instance {instance:?} is empty or duplicated"
            ));
            continue;
        }
        let matches = displays
            .iter()
            .filter(|display| display.id.pnp.as_ref().eq_ignore_ascii_case(instance))
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [] => errors.push(format!("Monitor action instance {instance} is missing")),
            [display] => {
                if *action != MonitorAction::None
                    && matches!(
                        display.connection,
                        ConnectionState::PhysicallyAbsent | ConnectionState::Unknown
                    )
                {
                    errors.push(format!(
                        "Monitor action instance {instance} is absent or its connection is unknown"
                    ));
                } else if *action == MonitorAction::Enable
                    && display.current_mode.is_none()
                    && display.supported_modes.is_empty()
                {
                    errors.push(format!(
                        "Monitor action instance {instance} has no usable mode to enable"
                    ));
                } else {
                    actions.insert(display.id.clone(), *action);
                }
            }
            _ => errors.push(format!("Monitor action instance {instance} is ambiguous")),
        }
    }
    if let Some(id) = &target_id {
        if [
            id.adapter.as_ref(),
            id.path.as_ref(),
            id.physical.as_ref(),
            id.pnp.as_ref(),
        ]
        .iter()
        .any(|part| part.is_empty())
        {
            errors.push("Saved display identity is incomplete".into());
        }
        if let Some(target) = displays.iter().find(|display| display.id == *id) {
            if matches!(
                target.connection,
                ConnectionState::PhysicallyAbsent | ConnectionState::Unknown
            ) {
                errors.push("Saved display target is absent or its connection is unknown".into());
            } else if !target.usable() && actions.get(id) != Some(&MonitorAction::Enable) {
                errors.push(
                    "Saved display target is inactive and the profile does not enable it".into(),
                );
            }
            if profile.mode.width == 0
                || profile.mode.height == 0
                || profile.mode.refresh_millihz == 0
                || profile.mode.bits_per_pixel == 0
                || !target.supports(&profile.mode)
            {
                errors.push("Saved display mode is unsupported by the selected target".into());
            }
        }
    }
    let mut projected_usable = displays
        .iter()
        .filter(|display| display.usable())
        .map(|display| display.id.clone())
        .collect::<BTreeSet<_>>();
    for (id, action) in &actions {
        match action {
            MonitorAction::Enable => {
                projected_usable.insert(id.clone());
            }
            MonitorAction::Disable => {
                projected_usable.remove(id);
            }
            MonitorAction::None => {}
        }
    }
    if projected_usable.is_empty() {
        errors.push("Profile would leave no usable display".into());
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(ProfilePlan::from_profile(
        profile,
        target_id.expect("validated target"),
        actions,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AdapterId, DisplayPathId, PhysicalTargetId, PnpInstanceId};
    use tempfile::tempdir;
    fn id(n: &str) -> DisplayId {
        DisplayId {
            adapter: AdapterId::from("gpu"),
            path: DisplayPathId::from(n),
            physical: PhysicalTargetId::from(n),
            pnp: PnpInstanceId::from(n),
        }
    }
    fn display(n: &str) -> DisplayState {
        DisplayState {
            id: id(n),
            name: "Same model".into(),
            primary: n == "a",
            connection: ConnectionState::Active,
            current_mode: Some(Mode::new(1920, 1080, 60, 32)),
            supported_modes: vec![Mode::new(1920, 1080, 60, 32)],
            position: (0, 0),
            enabled: true,
            clone_group: None,
        }
    }
    fn profile(n: &str) -> Profile {
        Profile {
            id: format!("profile-{n}"),
            name: format!("Profile {n}"),
            target: Some(TargetRef {
                id: id(n),
                label: "Same model".into(),
            }),
            monitor_name: Some("Same model".into()),
            monitor_device: Some("gpu".into()),
            mode: Mode::new(1920, 1080, 60, 32),
            width: 1920,
            height: 1080,
            frequency: 60,
            bpp: 32,
            monitor_actions: BTreeMap::new(),
            created: None,
            updated: None,
        }
    }
    #[test]
    fn imports_legacy_and_preserves_enable() {
        let d = tempdir().unwrap();
        let path = d.path().join("display_profiles.json");
        fs::write(&path, r#"[{"name":"old","width":1920,"height":1080,"frequency":60,"bpp":32,"monitor_name":"Same model","monitor_actions":{"X":"enable"},"disable_monitors":["Y"]}]"#).unwrap();
        let store = load_profiles(&path).unwrap();
        assert!(store.migrated_from_legacy);
        assert_eq!(store.profiles[0].action_for("X"), MonitorAction::Enable);
        assert_eq!(store.profiles[0].action_for("Y"), MonitorAction::Disable);
        save_profiles(&path, &store).unwrap();
        assert!(path.with_extension("json.legacy.bak").exists());
    }
    #[test]
    fn explicit_no_change_overrides_legacy_disable_and_round_trips() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        fs::write(
            &path,
            r#"[{"name":"Legacy","monitor_actions":{"a":"none"},"disable_monitors":["a"]}]"#,
        )
        .unwrap();
        let store = load_profiles(&path).unwrap();
        assert_eq!(
            store.profiles[0].monitor_actions.get("a"),
            Some(&MonitorAction::None)
        );
        save_profiles(&path, &store).unwrap();
        assert_eq!(
            load_profiles(&path).unwrap().profiles[0]
                .monitor_actions
                .get("a"),
            Some(&MonitorAction::None)
        );
    }
    #[test]
    fn malformed_is_recoverable_without_replacement() {
        let d = tempdir().unwrap();
        let path = d.path().join("display_profiles.json");
        fs::write(&path, "{broken").unwrap();
        assert!(matches!(
            load_profiles(&path),
            Err(ProfileError::Malformed { .. })
        ));
        assert_eq!(fs::read_to_string(path).unwrap(), "{broken");
    }
    #[test]
    fn legacy_same_name_is_ambiguous() {
        let p = Profile {
            id: "p".into(),
            name: "p".into(),
            target: None,
            monitor_name: Some("Same model".into()),
            monitor_device: Some("gpu".into()),
            mode: Mode::new(1920, 1080, 60, 32),
            width: 1920,
            height: 1080,
            frequency: 60,
            bpp: 32,
            monitor_actions: BTreeMap::new(),
            created: None,
            updated: None,
        };
        assert!(
            matches!(resolve_target(&p, &[display("a"), display("b")]), TargetResolution::Ambiguous(v) if v.len()==2)
        );
    }

    #[test]
    fn loading_missing_nested_path_is_read_only_and_save_creates_parents() {
        let directory = tempdir().unwrap();
        let parent = directory.path().join("DisplayMaster").join("profiles");
        let path = parent.join("display_profiles.json");
        let mut store = load_profiles(&path).unwrap();
        assert!(store.profiles.is_empty());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);

        store.profiles.push(profile("a"));
        save_profiles(&path, &store).unwrap();

        assert!(parent.is_dir());
        assert_eq!(load_profiles(&path).unwrap().profiles, store.profiles);
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    }

    #[test]
    fn repository_crud_persists_and_replaces_existing_file() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let mut repository = ProfileRepository::open(&path).unwrap();
        assert!(repository.profiles().is_empty());
        assert!(!path.exists());
        let mut saved = profile("a");
        saved
            .monitor_actions
            .insert("b".into(), MonitorAction::Enable);
        repository.upsert(saved.clone()).unwrap();
        assert_eq!(
            ProfileRepository::open(&path).unwrap().get(&saved.id),
            Some(&saved)
        );
        saved.name = "Updated".into();
        saved.mode = Mode::new(2560, 1440, 144, 32);
        repository.upsert(saved.clone()).unwrap();
        let reopened = ProfileRepository::open(&path).unwrap();
        let updated = reopened.get(&saved.id).unwrap();
        assert_eq!(updated.name, "Updated");
        assert_eq!(
            (updated.width, updated.height, updated.frequency),
            (2560, 1440, 144)
        );
        assert_eq!(updated.action_for("b"), MonitorAction::Enable);
        assert!(repository.remove(&saved.id).unwrap());
        assert!(!repository.remove(&saved.id).unwrap());
        assert!(ProfileRepository::open(&path)
            .unwrap()
            .profiles()
            .is_empty());
    }

    #[test]
    fn malformed_destination_cannot_be_overwritten_by_fresh_store() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let original = b"{broken\r\n";
        fs::write(&path, original).unwrap();
        assert!(ProfileRepository::open(&path).is_err());
        assert!(matches!(
            save_profiles(&path, &ProfileStore::default()),
            Err(ProfileError::Malformed { .. })
        ));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn repository_write_failure_preserves_memory_and_recovery_file() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let mut repository = ProfileRepository::open(&path).unwrap();
        repository.upsert(profile("a")).unwrap();
        let before = repository.profiles().to_vec();
        fs::write(&path, "not json").unwrap();
        assert!(repository.upsert(profile("b")).is_err());
        assert_eq!(repository.profiles(), before);
        assert!(repository.remove("profile-a").is_err());
        assert_eq!(repository.profiles(), before);
        assert!(repository.reload().is_err());
        assert_eq!(repository.profiles(), before);
        assert_eq!(fs::read_to_string(&path).unwrap(), "not json");
    }

    #[test]
    fn legacy_backup_is_exact_and_never_replaced() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let backup = directory.path().join("profiles.json.legacy.bak");
        let original =
            b"[\r\n {\"name\":\"Legacy\",\"width\":1920,\"height\":1080,\"frequency\":60}\r\n]\r\n";
        fs::write(&path, original).unwrap();
        let mut store = load_profiles(&path).unwrap();
        save_profiles(&path, &store).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
        store.profiles[0].name = "Edited".into();
        save_profiles(&path, &store).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
        assert_eq!(load_profiles(&path).unwrap().profiles[0].name, "Edited");
        fs::write(&backup, "existing recovery copy").unwrap();
        save_profiles(&path, &store).unwrap();
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "existing recovery copy"
        );
    }

    #[test]
    fn unknown_saved_action_blocks_overwrite_instead_of_disappearing() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let original = r#"[{"name":"Broken action","monitor_actions":{"a":"erase"}}]"#;
        fs::write(&path, original).unwrap();
        assert!(matches!(
            load_profiles(&path),
            Err(ProfileError::Invalid(_))
        ));
        assert!(save_profiles(&path, &ProfileStore::default()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn save_does_not_reuse_or_delete_an_existing_fixed_tmp_file() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        let unrelated = directory.path().join("profiles.json.tmp");
        fs::write(&unrelated, "unrelated operation").unwrap();
        let mut repository = ProfileRepository::open(&path).unwrap();
        repository.upsert(profile("a")).unwrap();
        repository.upsert(profile("b")).unwrap();
        assert_eq!(
            fs::read_to_string(&unrelated).unwrap(),
            "unrelated operation"
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn publish_new_file_never_overwrites_an_existing_destination() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("backup");
        fs::write(&path, "first copy").unwrap();
        let staged = StagedFile::write(&path, b"replacement").unwrap();
        assert_eq!(
            publish_file(&staged.path, &path, false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "first copy");
    }

    #[test]
    fn preview_selects_explicit_identity_among_identical_labels() {
        let plan = preview_profile(&profile("b"), &[display("a"), display("b")]).unwrap();
        assert_eq!(plan.target, id("b"));
    }

    #[test]
    fn missing_explicit_identity_never_falls_back_to_matching_label() {
        let errors = preview_profile(&profile("b"), &[display("a")]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("target is missing")));
    }

    #[test]
    fn preview_rejects_ambiguous_legacy_and_duplicate_explicit_identity() {
        let mut legacy = profile("a");
        legacy.target = None;
        let errors = preview_profile(&legacy, &[display("a"), display("b")]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("target is ambiguous")));
        let errors = preview_profile(&profile("a"), &[display("a"), display("a")]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("target is ambiguous")));
        legacy.monitor_name = None;
        legacy.monitor_device = None;
        assert_eq!(
            resolve_target(&legacy, &[display("a")]),
            TargetResolution::Missing
        );
    }

    #[test]
    fn preview_rejects_unsupported_mode_and_missing_action_instance() {
        let mut saved = profile("a");
        saved.mode = Mode::new(1920, 1080, 75, 32);
        saved
            .monitor_actions
            .insert("missing".into(), MonitorAction::Enable);
        let errors = preview_profile(&saved, &[display("a")]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("mode is unsupported")));
        assert!(errors
            .iter()
            .any(|error| error.contains("instance missing is missing")));
    }

    #[test]
    fn preview_rejects_ambiguous_or_case_duplicated_action_instance() {
        let mut saved = profile("a");
        saved
            .monitor_actions
            .insert("B".into(), MonitorAction::Enable);
        let mut duplicate = display("b");
        duplicate.id.path = DisplayPathId::from("other-path");
        let errors = preview_profile(&saved, &[display("a"), display("b"), duplicate]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("instance B is ambiguous")));
        saved
            .monitor_actions
            .insert("b".into(), MonitorAction::Disable);
        let errors = preview_profile(&saved, &[display("a"), display("b")]).unwrap_err();
        assert!(errors.iter().any(|error| error.contains("duplicated")));
    }

    #[test]
    fn inactive_target_requires_its_own_enable_and_supported_mode() {
        let mut inactive = display("b");
        inactive.connection = ConnectionState::Disabled;
        inactive.enabled = false;
        inactive.current_mode = None;
        let mut saved = profile("b");
        assert!(preview_profile(&saved, &[display("a"), inactive.clone()]).is_err());
        saved
            .monitor_actions
            .insert("B".into(), MonitorAction::Enable);
        saved
            .monitor_actions
            .insert("a".into(), MonitorAction::Disable);
        let plan = preview_profile(&saved, &[display("a"), inactive]).unwrap();
        assert_eq!(plan.target, id("b"));
        assert_eq!(
            plan.monitor_actions.get(&id("b")),
            Some(&MonitorAction::Enable)
        );
    }

    #[test]
    fn preview_rejects_absent_target_and_disabling_every_usable_display() {
        let mut saved = profile("a");
        saved
            .monitor_actions
            .insert("a".into(), MonitorAction::Disable);
        let errors = preview_profile(&saved, &[display("a")]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("no usable display")));
        let mut absent = display("a");
        absent.connection = ConnectionState::PhysicallyAbsent;
        let errors = preview_profile(&profile("a"), &[absent]).unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.contains("target is absent")));
    }
}
