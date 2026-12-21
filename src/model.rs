use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub frequency: u32,
    #[serde(default = "default_bpp")]
    pub bpp: u32,
}
fn default_bpp() -> u32 {
    32
}
impl Default for Mode {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            frequency: 60,
            bpp: 32,
        }
    }
}
impl Mode {
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0
            || self.height == 0
            || self.frequency == 0
            || ![8, 16, 24, 32].contains(&self.bpp)
        {
            Err(
                "Width, height and refresh rate must be positive; BPP must be 8, 16, 24 or 32"
                    .into(),
            )
        } else {
            Ok(())
        }
    }
    pub fn label(&self) -> String {
        format!(
            "{}x{} @ {} Hz  {} bpp",
            self.width, self.height, self.frequency, self.bpp
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Display {
    pub name: String,
    pub adapter: String,
    pub monitor_name: String,
    pub instance_id: String,
    pub active: bool,
    pub primary: bool,
    pub mode: Option<Mode>,
    pub x: i32,
    pub y: i32,
    pub modes: Vec<Mode>,
}
impl Display {
    pub fn label(&self) -> String {
        format!(
            "{}{} - {} ({})",
            if self.primary { "* " } else { "" },
            if self.monitor_name.is_empty() {
                &self.adapter
            } else {
                &self.monitor_name
            },
            self.name,
            if self.active {
                "active"
            } else {
                "disconnected"
            }
        )
    }
    pub fn phantom(&self) -> bool {
        !self.active && self.monitor_name.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Monitor {
    pub instance_id: String,
    pub name: String,
    pub status: String,
    pub enabled: bool,
    pub present: bool,
    pub problem: u32,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MonitorAction {
    #[default]
    None,
    Enable,
    Disable,
}
impl MonitorAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No change",
            Self::Enable => "Enable",
            Self::Disable => "Disable",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub monitor_name: String,
    pub monitor_device: String,
    #[serde(default)]
    pub monitor_instance: String,
    #[serde(flatten)]
    pub mode: Mode,
    #[serde(default)]
    pub monitor_actions: BTreeMap<String, MonitorAction>,
    #[serde(default)]
    pub disable_monitors: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl Profile {
    pub fn actions(&self) -> BTreeMap<String, MonitorAction> {
        let mut actions: BTreeMap<_, _> = self
            .disable_monitors
            .iter()
            .map(|id| (id.clone(), MonitorAction::Disable))
            .collect();
        for (id, action) in &self.monitor_actions {
            actions.retain(|old, _| !old.eq_ignore_ascii_case(id));
            actions.insert(id.clone(), *action);
        }
        actions
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.monitor_device.is_empty() {
            return Err("Profile name and target display are required".into());
        }
        self.mode.validate()
    }
}

/// Unknown inventory and missing/ambiguous identities fail before sending writes.
pub fn validate_monitor_actions(
    actions: &BTreeMap<String, MonitorAction>,
    monitors: &[Monitor],
    displays: &[Display],
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for (id, action) in actions {
        if *action == MonitorAction::None {
            continue;
        }
        if !seen.insert(id.to_ascii_uppercase()) {
            return Err(format!("Duplicate monitor instance: {id}"));
        }
        let matches: Vec<_> = monitors
            .iter()
            .filter(|m| m.instance_id.eq_ignore_ascii_case(id))
            .collect();
        if matches.len() != 1 || !matches[0].present {
            return Err(format!("Monitor missing, absent or ambiguous: {id}"));
        }
    }
    if actions.values().any(|a| *a == MonitorAction::Disable) {
        let survives = displays
            .iter()
            .filter(|d| d.active && d.mode.is_some() && !d.instance_id.is_empty())
            .any(|d| {
                monitors.iter().any(|m| {
                    m.present && m.enabled && m.instance_id.eq_ignore_ascii_case(&d.instance_id)
                }) && !actions.iter().any(|(id, a)| {
                    *a == MonitorAction::Disable && id.eq_ignore_ascii_case(&d.instance_id)
                })
            });
        if !survives {
            return Err("Cannot disable: no verified active display would survive. Enable and extend a replacement first.".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_profile_keeps_fields_and_explicit_no_change() {
        let p: Profile = serde_json::from_str(r#"{"id":"p","name":"Old","monitor_device":"DISPLAY1","width":1920,"height":1080,"frequency":60,"disable_monitors":["MON"],"monitor_actions":{"mon":"none"},"created":"2020"}"#).unwrap();
        assert_eq!(p.mode.bpp, 32);
        assert_eq!(p.actions().len(), 1);
        assert_eq!(p.actions()["mon"], MonitorAction::None);
        assert_eq!(serde_json::to_value(p).unwrap()["created"], "2020");
    }
    #[test]
    fn invalid_modes_and_unknown_actions_are_rejected() {
        assert!(
            Mode {
                width: 0,
                ..Mode::default()
            }
            .validate()
            .is_err()
        );
        assert!(serde_json::from_str::<MonitorAction>("\"erase\"").is_err());
    }
    #[test]
    fn disable_fails_closed_without_usable_display() {
        let monitors = vec![Monitor {
            instance_id: "A".into(),
            name: "A".into(),
            status: "OK".into(),
            enabled: true,
            present: true,
            problem: 0,
        }];
        let actions = BTreeMap::from([("A".into(), MonitorAction::Disable)]);
        assert!(validate_monitor_actions(&actions, &monitors, &[]).is_err());
        assert!(validate_monitor_actions(&actions, &[], &[]).is_err());
    }
}
