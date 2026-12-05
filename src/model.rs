use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);
        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }
        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}
id_type!(AdapterId);
id_type!(DisplayPathId);
id_type!(PhysicalTargetId);
id_type!(PnpInstanceId);

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct DisplayId {
    pub adapter: AdapterId,
    pub path: DisplayPathId,
    pub physical: PhysicalTargetId,
    pub pnp: PnpInstanceId,
}
impl DisplayId {
    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.adapter, self.path, self.physical, self.pnp
        )
    }
}

impl fmt::Display for DisplayId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}|{}|{}|{}",
            self.adapter, self.path, self.physical, self.pnp
        )
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConnectionState {
    Active,
    SoftwareDisconnected,
    Disabled,
    PhysicallyAbsent,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh_millihz: u32,
    pub bits_per_pixel: u16,
}
impl Mode {
    pub const fn new(width: u32, height: u32, refresh_hz: u32, bits_per_pixel: u16) -> Self {
        Self {
            width,
            height,
            refresh_millihz: refresh_hz * 1_000,
            bits_per_pixel,
        }
    }
    pub fn refresh_hz(&self) -> f32 {
        self.refresh_millihz as f32 / 1_000.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DisplayState {
    pub id: DisplayId,
    pub name: String,
    pub primary: bool,
    pub connection: ConnectionState,
    pub current_mode: Option<Mode>,
    pub supported_modes: Vec<Mode>,
    pub position: (i32, i32),
    pub enabled: bool,
    /// Set for a display participating in a per-monitor clone pair. The global
    /// Duplicate preset remains separate from this relationship.
    #[serde(default)]
    pub clone_group: Option<String>,
}
impl DisplayState {
    pub fn usable(&self) -> bool {
        self.connection == ConnectionState::Active && self.enabled && self.current_mode.is_some()
    }
    pub fn supports(&self, mode: &Mode) -> bool {
        self.supported_modes.iter().any(|m| m == mode)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MonitorAction {
    #[default]
    None,
    Enable,
    Disable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TargetRef {
    pub id: DisplayId,
    pub label: String,
}
