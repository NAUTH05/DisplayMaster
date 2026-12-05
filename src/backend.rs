use crate::model::{ConnectionState, DisplayId, DisplayState, Mode, MonitorAction};
use std::collections::HashSet;
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub displays: Vec<DisplayState>,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum BackendError {
    #[error("snapshot verification: {0}")]
    Verification(String),
    #[error("native display backend: {0}")]
    Native(String),
    #[error("display target {0} is not present")]
    NotFound(String),
    #[error("display target {0} is not active")]
    Inactive(String),
    #[error("mode is unsupported by {0}")]
    UnsupportedMode(String),
    #[error("operation would leave no usable display")]
    LastUsableDisplay,
    #[error("simulated backend failure: {0}")]
    Simulated(String),
    #[error("display {0} disappeared before rollback")]
    DisappearedDuringRestore(String),
    #[error("topology pair is invalid: {0}")]
    InvalidTopology(String),
}

/// The only operations needed by the state machine. The Windows adapter maps
/// these methods to generated `windows` crate bindings (QueryDisplayConfig /
/// SetDisplayConfig and PnP APIs); tests use `FakeBackend` below.
pub trait DisplayBackend {
    fn enumerate(&self) -> Vec<DisplayState>;
    fn snapshot(&self) -> Snapshot;
    /// Fallible enumeration for adapters that must query the operating system.
    /// Callers making safety decisions must not turn a failed query into an
    /// empty display list.
    fn try_enumerate(&self) -> Result<Vec<DisplayState>, BackendError> {
        Ok(self.enumerate())
    }
    /// Capture the state that a temporary operation will restore. Native
    /// adapters can override this to retain their complete topology records.
    fn try_snapshot(&self) -> Result<Snapshot, BackendError> {
        self.try_enumerate().map(|displays| Snapshot { displays })
    }
    /// Re-read all state that the snapshot represents. Native adapters must
    /// additionally verify captured settings not exposed by `DisplayState`,
    /// such as exact PnP enablement and a touched persisted topology database.
    fn verify_snapshot(&self, snapshot: &Snapshot) -> Result<(), BackendError> {
        let observed = self.try_enumerate()?;
        let differences = crate::lifecycle::verification_errors(snapshot, &observed);
        if differences.is_empty() {
            Ok(())
        } else {
            Err(BackendError::Verification(differences.join("; ")))
        }
    }
    fn set_mode(&mut self, id: &DisplayId, mode: &Mode) -> Result<(), BackendError>;
    fn set_monitor_action(
        &mut self,
        id: &DisplayId,
        action: MonitorAction,
    ) -> Result<(), BackendError>;
    fn set_primary(&mut self, id: &DisplayId) -> Result<(), BackendError>;
    fn clone_pair(&mut self, source: &DisplayId, target: &DisplayId) -> Result<(), BackendError>;
    fn extend(&mut self, id: &DisplayId) -> Result<(), BackendError>;
    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), BackendError>;
}

#[derive(Clone, Debug)]
pub struct FakeBackend {
    displays: Vec<DisplayState>,
    fail_modes: HashSet<DisplayId>,
    fail_actions: HashSet<DisplayId>,
    fail_restore: bool,
}

impl FakeBackend {
    pub fn new(displays: Vec<DisplayState>) -> Self {
        Self {
            displays,
            fail_modes: HashSet::new(),
            fail_actions: HashSet::new(),
            fail_restore: false,
        }
    }
    pub fn displays(&self) -> &[DisplayState] {
        &self.displays
    }
    pub fn fail_mode_for(&mut self, id: DisplayId) {
        self.fail_modes.insert(id);
    }
    pub fn fail_action_for(&mut self, id: DisplayId) {
        self.fail_actions.insert(id);
    }
    pub fn set_restore_failure(&mut self, value: bool) {
        self.fail_restore = value;
    }
    pub fn unplug(&mut self, id: &DisplayId) {
        if let Some(d) = self.find_mut(id) {
            d.connection = ConnectionState::PhysicallyAbsent;
            d.enabled = false;
            d.current_mode = None;
        }
    }
    fn find(&self, id: &DisplayId) -> Option<&DisplayState> {
        self.displays.iter().find(|d| &d.id == id)
    }
    fn find_mut(&mut self, id: &DisplayId) -> Option<&mut DisplayState> {
        self.displays.iter_mut().find(|d| &d.id == id)
    }
    fn require(&self, id: &DisplayId) -> Result<&DisplayState, BackendError> {
        self.find(id)
            .ok_or_else(|| BackendError::NotFound(id.key()))
    }
    fn usable_count(&self) -> usize {
        self.displays.iter().filter(|d| d.usable()).count()
    }
    pub fn state(&self, id: &DisplayId) -> Option<&DisplayState> {
        self.find(id)
    }
}

impl DisplayBackend for FakeBackend {
    fn enumerate(&self) -> Vec<DisplayState> {
        self.displays.clone()
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            displays: self.displays.clone(),
        }
    }

    fn set_mode(&mut self, id: &DisplayId, mode: &Mode) -> Result<(), BackendError> {
        let d = self.require(id)?;
        if d.connection != ConnectionState::Active || !d.enabled {
            return Err(BackendError::Inactive(id.key()));
        }
        if !d.supports(mode) {
            return Err(BackendError::UnsupportedMode(id.key()));
        }
        if self.fail_modes.contains(id) {
            return Err(BackendError::Simulated(format!("mode {}", id.key())));
        }
        self.find_mut(id).expect("required above").current_mode = Some(mode.clone());
        Ok(())
    }

    fn set_monitor_action(
        &mut self,
        id: &DisplayId,
        action: MonitorAction,
    ) -> Result<(), BackendError> {
        self.require(id)?;
        if self.fail_actions.contains(id) {
            return Err(BackendError::Simulated(format!("action {}", id.key())));
        }
        match action {
            MonitorAction::None => Ok(()),
            MonitorAction::Enable => {
                let d = self.find_mut(id).expect("required above");
                d.enabled = true;
                d.connection = ConnectionState::Active;
                if d.current_mode.is_none() {
                    d.current_mode = d.supported_modes.first().cloned();
                }
                Ok(())
            }
            MonitorAction::Disable => {
                if self.usable_count() <= 1 {
                    return Err(BackendError::LastUsableDisplay);
                }
                let d = self.find_mut(id).expect("required above");
                d.enabled = false;
                d.connection = ConnectionState::Disabled;
                d.current_mode = None;
                Ok(())
            }
        }
    }

    fn set_primary(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let d = self.require(id)?;
        if !d.usable() {
            return Err(BackendError::Inactive(id.key()));
        }
        for item in &mut self.displays {
            item.primary = item.id == *id;
        }
        Ok(())
    }

    fn clone_pair(&mut self, source: &DisplayId, target: &DisplayId) -> Result<(), BackendError> {
        if source == target {
            return Err(BackendError::InvalidTopology(
                "source and target are identical".into(),
            ));
        }
        let source_state = self.require(source)?.clone();
        let target_state = self.require(target)?.clone();
        if !source_state.usable() || !target_state.usable() {
            return Err(BackendError::InvalidTopology(
                "both displays must be usable".into(),
            ));
        }
        let group = source.key();
        let source_mode = source_state.current_mode.clone();
        let source_pos = source_state.position;
        let s = self.find_mut(source).expect("required above");
        s.clone_group = Some(group.clone());
        let t = self.find_mut(target).expect("required above");
        t.clone_group = Some(group);
        t.position = source_pos;
        t.current_mode = source_mode;
        Ok(())
    }

    fn extend(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let d = self.require(id)?.clone();
        if !d.usable() {
            return Err(BackendError::Inactive(id.key()));
        }
        let right = self
            .displays
            .iter()
            .filter(|x| x.id != *id && x.usable())
            .map(|x| x.position.0 + x.current_mode.as_ref().map_or(0, |m| m.width as i32))
            .max()
            .unwrap_or(0);
        let target = self.find_mut(id).expect("required above");
        target.position = (right, 0);
        target.clone_group = None;
        Ok(())
    }

    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), BackendError> {
        if self.fail_restore {
            return Err(BackendError::Simulated("restore".into()));
        }
        for current in &self.displays {
            if current.connection == ConnectionState::PhysicallyAbsent
                && snapshot
                    .displays
                    .iter()
                    .any(|saved| saved.id == current.id && saved.usable())
            {
                return Err(BackendError::DisappearedDuringRestore(current.id.key()));
            }
        }
        self.displays = snapshot.displays.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AdapterId, DisplayPathId, PhysicalTargetId, PnpInstanceId};
    fn id(n: &str) -> DisplayId {
        DisplayId {
            adapter: AdapterId::from("gpu"),
            path: DisplayPathId::from(n),
            physical: PhysicalTargetId::from(n),
            pnp: PnpInstanceId::from(n),
        }
    }
    fn d(n: &str, x: i32) -> DisplayState {
        DisplayState {
            id: id(n),
            name: format!("Monitor {n}"),
            primary: n == "a",
            connection: ConnectionState::Active,
            current_mode: Some(Mode::new(1920, 1080, 60, 32)),
            supported_modes: vec![
                Mode::new(1920, 1080, 60, 32),
                Mode::new(2560, 1440, 144, 32),
            ],
            position: (x, 0),
            enabled: true,
            clone_group: None,
        }
    }
    #[test]
    fn same_model_targets_remain_distinct() {
        let b = FakeBackend::new(vec![d("a", 0), d("b", 1920)]);
        assert_ne!(b.displays()[0].id, b.displays()[1].id);
    }
    #[test]
    fn clone_only_changes_pair() {
        let a = id("a");
        let b = id("b");
        let c = id("c");
        let mut be = FakeBackend::new(vec![d("a", 0), d("b", 1920), d("c", 3840)]);
        let c_before = be.state(&c).unwrap().clone();
        be.clone_pair(&a, &b).unwrap();
        assert_eq!(be.state(&b).unwrap().clone_group, Some(a.key()));
        assert_eq!(be.state(&c).unwrap(), &c_before);
    }
    #[test]
    fn last_usable_display_is_protected() {
        let a = id("a");
        let mut be = FakeBackend::new(vec![d("a", 0)]);
        assert_eq!(
            be.set_monitor_action(&a, MonitorAction::Disable),
            Err(BackendError::LastUsableDisplay)
        );
    }
}
