use crate::model::{ConnectionState, DisplayId, DisplayState, Mode, MonitorAction, TargetRef};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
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

fn convert(raw: RawProfile, index: usize) -> Profile {
    let mut actions = BTreeMap::new();
    for (instance, value) in raw.monitor_actions {
        if let Some(action) = parse_action(&value) {
            if action != MonitorAction::None {
                actions.insert(instance, action);
            }
        }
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
    Profile {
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
    }
}

/// Read profiles without ever replacing a malformed file. Legacy entries are
/// normalized in memory and marked so `save_profiles` can make a backup first.
pub fn load_profiles(path: impl AsRef<Path>) -> Result<ProfileStore, ProfileError> {
    let path = path.as_ref().to_path_buf();
    let text = fs::read_to_string(&path).map_err(|source| ProfileError::Read {
        path: path.clone(),
        source,
    })?;
    let shape: FileShape =
        serde_json::from_str(&text).map_err(|source| ProfileError::Malformed {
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
            .collect(),
        migrated_from_legacy: migrated,
        source_path: Some(path),
    })
}

/// Save normalized profiles atomically. When importing label-based profiles,
/// retain the exact original bytes as `<file>.legacy.bak` before replacing it.
pub fn save_profiles(path: impl AsRef<Path>, store: &ProfileStore) -> Result<(), ProfileError> {
    let path = path.as_ref().to_path_buf();
    if store.migrated_from_legacy && path.exists() {
        let backup = path.with_extension("json.legacy.bak");
        fs::copy(&path, &backup).map_err(|source| ProfileError::Write {
            path: backup,
            source,
        })?;
    }
    let tmp = path.with_extension("json.tmp");
    let encoded = serde_json::to_vec_pretty(&store.profiles)?;
    fs::write(&tmp, encoded).map_err(|source| ProfileError::Write {
        path: tmp.clone(),
        source,
    })?;
    fs::rename(&tmp, &path).map_err(|source| ProfileError::Write { path, source })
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
        return if displays.iter().any(|d| d.id == target.id) {
            TargetResolution::Resolved(target.id.clone())
        } else {
            TargetResolution::Missing
        };
    }
    let mut matches = displays
        .iter()
        .filter(|d| {
            let device_matches = profile.monitor_device.as_deref().map_or(true, |x| {
                x == d.id.adapter.as_ref() || x == d.id.path.as_ref() || x == d.id.physical.as_ref()
            });
            device_matches
                && profile
                    .monitor_name
                    .as_deref()
                    .map_or(true, |x| x == d.name)
                && d.connection != ConnectionState::PhysicallyAbsent
        })
        .map(|d| d.id.clone())
        .collect::<Vec<_>>();
    matches.sort();
    matches.dedup();
    match matches.as_slice() {
        [] => TargetResolution::Missing,
        [one] => TargetResolution::Resolved(one.clone()),
        _ => TargetResolution::Ambiguous(matches),
    }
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
}
