//! Native identity-addressed Windows display operations. Discovery never writes.
#[path = "windows_devices.rs"]
mod devices;
use crate::{
    AdapterId, BackendError, ConnectionState, DisplayBackend, DisplayId, DisplayPathId,
    DisplayState, Mode, MonitorAction, PhysicalTargetId, PnpInstanceId, Snapshot,
};
pub use devices::{
    run_device_helper_from_args, PnpAction, PnpActionResult, PnpActionStatus, PnpDevice,
};
use std::{cell::RefCell, collections::BTreeMap, mem::size_of};
use thiserror::Error;
use windows::{
    core::{Error as WinError, PCWSTR},
    Win32::{
        Devices::Display::*,
        Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID, POINTL, WIN32_ERROR},
        Graphics::Gdi::*,
    },
};

#[derive(Debug, Error)]
#[error("{0}")]
pub struct NativeError(pub String);
impl From<WinError> for NativeError {
    fn from(value: WinError) -> Self {
        Self(value.to_string())
    }
}
impl From<NativeError> for BackendError {
    fn from(value: NativeError) -> Self {
        Self::Native(value.0)
    }
}
#[derive(Clone)]
struct NativeConfig {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}
#[derive(Clone)]
struct LiveTarget {
    state: DisplayState,
    path: DISPLAYCONFIG_PATH_INFO,
    gdi_name: String,
}
struct Inventory {
    config: NativeConfig,
    targets: Vec<LiveTarget>,
    devices: Vec<PnpDevice>,
}
#[derive(Clone)]
struct SavedConfig {
    displays: Vec<DisplayState>,
    config: NativeConfig,
    devices: Vec<PnpDevice>,
    database: NativeConfig,
    database_touched: bool,
}
/// Construct and call on a worker thread. Read methods never request elevation.
pub struct WindowsBackend {
    cached: Vec<DisplayState>,
    expected_keep: RefCell<Vec<DisplayState>>,
    snapshots: RefCell<Vec<SavedConfig>>,
    last_error: RefCell<Option<String>>,
}
impl WindowsBackend {
    pub fn discover() -> Result<Self, NativeError> {
        let inventory = read_inventory()?;
        Ok(Self {
            cached: inventory.targets.into_iter().map(|t| t.state).collect(),
            expected_keep: RefCell::new(Vec::new()),
            snapshots: RefCell::new(Vec::new()),
            last_error: RefCell::new(None),
        })
    }
    pub fn refresh(&mut self) -> Result<(), NativeError> {
        self.cached = self.try_enumerate()?;
        Ok(())
    }
    pub fn try_enumerate(&self) -> Result<Vec<DisplayState>, NativeError> {
        match read_inventory() {
            Ok(inventory) => {
                *self.last_error.borrow_mut() = None;
                Ok(inventory.targets.into_iter().map(|t| t.state).collect())
            }
            Err(e) => {
                *self.last_error.borrow_mut() = Some(e.to_string());
                Err(e)
            }
        }
    }
    pub fn last_error(&self) -> Option<String> {
        self.last_error.borrow().clone()
    }
    pub fn devices(&self) -> Result<Vec<PnpDevice>, NativeError> {
        devices::enumerate_devices()
    }
    /// PnP changes are deliberately separate from reversible desktop settings.
    pub fn device_action(&mut self, id: &PnpInstanceId, action: PnpAction) -> PnpActionResult {
        let result = devices::perform_action(id, action);
        if let Err(error) = self.refresh() {
            *self.last_error.borrow_mut() = Some(error.to_string());
        } else if result.status == PnpActionStatus::Success {
            *self.expected_keep.borrow_mut() = self.cached.clone();
        }
        result
    }
    pub fn disconnect(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let target = require_target(&inventory, id)?;
        if !target.state.usable() {
            return Err(BackendError::Inactive(id.key()));
        }
        if inventory
            .targets
            .iter()
            .filter(|t| t.state.usable())
            .count()
            <= 1
        {
            return Err(BackendError::LastUsableDisplay);
        }
        let mut proposed = inventory.config.clone();
        proposed.paths.retain(|p| !same_target(p, &target.path));
        let surviving = inventory
            .targets
            .iter()
            .find(|t| t.state.id != *id && t.state.usable())
            .ok_or(BackendError::LastUsableDisplay)?;
        let offset = if target.state.primary
            && !proposed.paths.iter().any(|p| same_source(p, &target.path))
        {
            surviving.state.position
        } else {
            (0, 0)
        };
        if offset != (0, 0) {
            for mode in &mut proposed.modes {
                if mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                    unsafe {
                        mode.Anonymous.sourceMode.position.x -= offset.0;
                        mode.Anonymous.sourceMode.position.y -= offset.1;
                    }
                }
            }
            proposed
                .paths
                .sort_by_key(|p| !same_source(p, &surviving.path));
        }
        let changed: Vec<_> = inventory
            .targets
            .iter()
            .filter(|t| t.state.usable())
            .map(|t| &t.state.id)
            .collect();
        self.apply_verified(&inventory, proposed, &changed, false, |after| {
            after.iter().all(|d| d.id != *id || !d.usable())
                && inventory
                    .targets
                    .iter()
                    .filter(|t| t.state.usable() && t.state.id != *id)
                    .all(|before| {
                        after.iter().any(|current| {
                            current.id == before.state.id
                                && current.usable()
                                && current.current_mode == before.state.current_mode
                                && current.position
                                    == (
                                        before.state.position.0 - offset.0,
                                        before.state.position.1 - offset.1,
                                    )
                        })
                    })
        })
    }
    pub fn reconnect(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let target = require_target(&inventory, id)?;
        if target.state.usable() {
            return Ok(());
        }
        if !target.path.targetInfo.targetAvailable.as_bool()
            || target.state.connection == ConnectionState::Disabled
        {
            return Err(BackendError::Inactive(id.key()));
        }
        let mut proposed = inventory.config.clone();
        let mut path = select_free_source(&inventory, target)?;
        path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        path.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        proposed.paths.push(path);
        self.apply_verified(&inventory, proposed, &[id], true, |after| {
            after.iter().any(|d| d.id == *id && d.usable())
        })
    }
    /// Save to the Windows database only after the user keeps verified settings.
    pub fn persist(&mut self) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let current: Vec<_> = inventory
            .targets
            .iter()
            .map(|target| target.state.clone())
            .collect();
        if !display_states_match(&self.expected_keep.borrow(), &current) {
            return Err(BackendError::Native(
                "display state changed after the last verified operation; Revert or refresh before keeping settings".into(),
            ));
        }
        let mut snapshots = self.snapshots.borrow_mut();
        let saved = snapshots.last_mut().ok_or_else(|| {
            BackendError::Native("cannot keep settings without a native rollback snapshot".into())
        })?;
        // Save may partially succeed before returning an error. Restore must
        // therefore recover both the database and the temporary desktop.
        saved.database_touched = true;
        drop(snapshots);
        let result = set_config(&inventory.config, SDC_APPLY | SDC_SAVE_TO_DATABASE, false)
            .and_then(|()| {
                let after = read_inventory()?;
                verify_inventory_matches(&inventory, &after)?;
                let saved = query_paths(QDC_DATABASE_CURRENT)?;
                if !configs_match(&inventory.config, &saved) {
                    return Err(NativeError(
                        "Windows database did not retain the kept display configuration".into(),
                    ));
                }
                Ok(after
                    .targets
                    .into_iter()
                    .map(|target| target.state)
                    .collect())
            });
        match result {
            Ok(displays) => {
                self.cached = displays;
                Ok(())
            }
            Err(error) => Err(self.recover_after_failure(&inventory, error)),
        }
    }
    /// An OS error does not establish that a display write had no effect.
    /// Keep the operation failed, but verify the old state or attempt recovery.
    fn recover_after_failure(&mut self, before: &Inventory, reason: NativeError) -> BackendError {
        if let Ok(current) = read_inventory() {
            if verify_inventory_matches(before, &current).is_ok() {
                self.cached = current
                    .targets
                    .into_iter()
                    .map(|target| target.state)
                    .collect();
                return BackendError::Native(format!(
                    "{reason}; original display state verified unchanged"
                ));
            }
        }
        let attempted = set_config(&before.config, SDC_VALIDATE, false)
            .and_then(|()| set_config(&before.config, SDC_APPLY, false));
        // Read even when the restore API fails: its return code alone cannot
        // establish whether Windows changed the topology before failing.
        let verified = read_inventory().and_then(|current| {
            verify_inventory_matches(before, &current)?;
            Ok(current
                .targets
                .into_iter()
                .map(|target| target.state)
                .collect())
        });
        let message = match (attempted, verified) {
            (Ok(()), Ok(displays)) => {
                self.cached = displays;
                format!("{reason}; original display state verified restored")
            }
            (Err(restore), Ok(displays)) => {
                self.cached = displays;
                format!("{reason}; original display state verified after recovery; restore API reported: {restore}")
            }
            (attempted, Err(verification)) => {
                let api_error = attempted
                    .err()
                    .map_or_else(String::new, |error| format!("; restore API: {error}"));
                format!("{reason}; recovery is not verified: {verification}{api_error}")
            }
        };
        *self.last_error.borrow_mut() = Some(message.clone());
        BackendError::Native(message)
    }
    fn apply_verified(
        &mut self,
        before: &Inventory,
        proposed: NativeConfig,
        changed: &[&DisplayId],
        allow: bool,
        predicate: impl FnOnce(&[DisplayState]) -> bool,
    ) -> Result<(), BackendError> {
        set_config(&proposed, SDC_VALIDATE, allow)?;
        if let Err(error) = set_config(&proposed, SDC_APPLY, allow) {
            return Err(self.recover_after_failure(before, error));
        }
        let verified = read_inventory().and_then(|after| {
            // CCD source identity distinguishes clones from overlapping
            // extended displays. Verify every proposed source/target relation.
            for expected in &proposed.paths {
                if !after.targets.iter().any(|target| {
                    active(&target.path)
                        && same_target(&target.path, expected)
                        && same_source(&target.path, expected)
                }) {
                    return Err(NativeError(
                        "Windows changed a requested source/target assignment".into(),
                    ));
                }
            }
            let states: Vec<_> = after.targets.into_iter().map(|t| t.state).collect();
            if !states.iter().any(DisplayState::usable) || !predicate(&states) {
                return Err(NativeError(
                    "Windows did not apply the requested target state".into(),
                ));
            }
            for previous in &before.targets {
                if !changed.contains(&&previous.state.id)
                    && previous.state.usable()
                    && !states
                        .iter()
                        .any(|d| unchanged_geometry(&previous.state, d))
                {
                    return Err(NativeError(format!(
                        "Windows changed unrelated target {}",
                        previous.state.id.key()
                    )));
                }
            }
            Ok(states)
        });
        match verified {
            Ok(states) => {
                *self.expected_keep.borrow_mut() = states.clone();
                self.cached = states;
                Ok(())
            }
            Err(error) => Err(self.recover_after_failure(before, error)),
        }
    }
}
impl DisplayBackend for WindowsBackend {
    fn enumerate(&self) -> Vec<DisplayState> {
        self.try_enumerate().unwrap_or_else(|_| self.cached.clone())
    }
    fn try_enumerate(&self) -> Result<Vec<DisplayState>, BackendError> {
        WindowsBackend::try_enumerate(self).map_err(Into::into)
    }
    fn snapshot(&self) -> Snapshot {
        self.try_snapshot().unwrap_or_else(|_| Snapshot {
            displays: self.cached.clone(),
        })
    }
    fn try_snapshot(&self) -> Result<Snapshot, BackendError> {
        let inventory = read_inventory()?;
        let database = query_paths(QDC_DATABASE_CURRENT)?;
        let displays: Vec<_> = inventory.targets.into_iter().map(|t| t.state).collect();
        let mut saved = self.snapshots.borrow_mut();
        if saved.len() >= 16 {
            saved.remove(0);
        }
        saved.push(SavedConfig {
            displays: displays.clone(),
            config: inventory.config,
            devices: inventory.devices,
            database,
            database_touched: false,
        });
        *self.expected_keep.borrow_mut() = displays.clone();
        Ok(Snapshot { displays })
    }
    fn verify_snapshot(&self, snapshot: &Snapshot) -> Result<(), BackendError> {
        let snapshots = self.snapshots.borrow();
        let saved = snapshots
            .iter()
            .rev()
            .find(|saved| saved.displays == snapshot.displays)
            .ok_or_else(|| {
                BackendError::Native("native verification snapshot is no longer available".into())
            })?;
        let current = read_inventory()?;
        let states: Vec<_> = current
            .targets
            .iter()
            .map(|target| target.state.clone())
            .collect();
        if !display_states_match(&snapshot.displays, &states)
            || !configs_match(&saved.config, &current.config)
        {
            return Err(BackendError::Native(
                "fresh display configuration differs from the native snapshot".into(),
            ));
        }
        let same_present_devices = |expected: &[PnpDevice], actual: &[PnpDevice]| {
            expected
                .iter()
                .filter(|device| device.present)
                .all(|before| {
                    actual.iter().any(|after| {
                        after.present
                            && after.instance_id == before.instance_id
                            && after.enabled == before.enabled
                    })
                })
        };
        if !same_present_devices(&saved.devices, &current.devices)
            || !same_present_devices(&current.devices, &saved.devices)
        {
            return Err(BackendError::Native(
                "fresh exact-instance PnP state differs from the native snapshot".into(),
            ));
        }
        if saved.database_touched
            && !configs_match(&saved.database, &query_paths(QDC_DATABASE_CURRENT)?)
        {
            return Err(BackendError::Native(
                "saved Windows display database differs from the native snapshot".into(),
            ));
        }
        Ok(())
    }
    fn set_mode(&mut self, id: &DisplayId, mode: &Mode) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let target = require_target(&inventory, id)?;
        if !target.state.usable() {
            return Err(BackendError::Inactive(id.key()));
        }
        if !target.state.supports(mode) {
            return Err(BackendError::UnsupportedMode(id.key()));
        }
        let gdi = wide(&target.gdi_name);
        let native = enum_modes(&target.gdi_name)
            .into_iter()
            .find(|dm| mode_matches(&mode_from_gdi(dm), mode))
            .ok_or_else(|| BackendError::UnsupportedMode(id.key()))?;
        let test = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(gdi.as_ptr()), Some(&native), None, CDS_TEST, None)
        };
        if test != DISP_CHANGE_SUCCESSFUL {
            return Err(BackendError::Native(format!(
                "mode validation failed: {}",
                test.0
            )));
        }
        let applied = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(gdi.as_ptr()), Some(&native), None, CDS_TYPE(0), None)
        };
        if applied != DISP_CHANGE_SUCCESSFUL {
            return Err(self.recover_after_failure(
                &inventory,
                NativeError(format!("mode apply failed: {}", applied.0)),
            ));
        }
        let verification = read_inventory().and_then(|observed| {
            // A mode change operates on a source. Every target that shared
            // that source must survive, including all members of a clone set.
            for previous in inventory
                .targets
                .iter()
                .filter(|other| other.state.usable())
            {
                if !observed.targets.iter().any(|actual| {
                    actual.state.id == previous.state.id
                        && actual.state.usable()
                        && same_source(&actual.path, &previous.path)
                }) {
                    return Err(NativeError(
                        "mode change altered an active source/target relationship".into(),
                    ));
                }
            }
            let after: Vec<_> = observed
                .targets
                .into_iter()
                .map(|target| target.state)
                .collect();
            if after.iter().any(|d| {
                d.id == *id
                    && d.current_mode
                        .as_ref()
                        .is_some_and(|m| mode_matches(m, mode))
            }) && inventory
                .targets
                .iter()
                .filter(|other| other.state.usable() && !same_source(&other.path, &target.path))
                .all(|other| {
                    after
                        .iter()
                        .any(|state| unchanged_desktop(&other.state, state))
                })
            {
                Ok(after)
            } else {
                Err(NativeError("mode verification failed".into()))
            }
        });
        match verification {
            Ok(after) => {
                *self.expected_keep.borrow_mut() = after.clone();
                self.cached = after;
                Ok(())
            }
            Err(error) => Err(self.recover_after_failure(&inventory, error)),
        }
    }
    fn set_monitor_action(
        &mut self,
        id: &DisplayId,
        action: MonitorAction,
    ) -> Result<(), BackendError> {
        if action == MonitorAction::None {
            return Ok(());
        }
        let inventory = read_inventory()?;
        require_target(&inventory, id)?;
        let result = self.device_action(
            &id.pnp,
            match action {
                MonitorAction::Enable => PnpAction::Enable,
                MonitorAction::Disable => PnpAction::Disable,
                MonitorAction::None => unreachable!(),
            },
        );
        if result.status == PnpActionStatus::Success {
            Ok(())
        } else {
            Err(BackendError::Native(result.message))
        }
    }
    fn set_primary(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let target = require_target(&inventory, id)?;
        if !target.state.usable() {
            return Err(BackendError::Inactive(id.key()));
        }
        let offset = target.state.position;
        let mut proposed = inventory.config.clone();
        for mode in &mut proposed.modes {
            if mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                unsafe {
                    mode.Anonymous.sourceMode.position.x -= offset.0;
                    mode.Anonymous.sourceMode.position.y -= offset.1;
                }
            }
        }
        proposed
            .paths
            .sort_by_key(|p| !same_source(p, &target.path));
        let all: Vec<_> = inventory.targets.iter().map(|t| &t.state.id).collect();
        self.apply_verified(&inventory, proposed, &all, false, |after| {
            after.iter().any(|d| d.id == *id && d.primary)
        })
    }
    fn clone_pair(&mut self, source: &DisplayId, target: &DisplayId) -> Result<(), BackendError> {
        if source == target {
            return Err(BackendError::InvalidTopology(
                "source and target are identical".into(),
            ));
        }
        let inventory = read_inventory()?;
        let from = require_target(&inventory, source)?;
        let to = require_target(&inventory, target)?;
        if !from.state.usable() || !to.state.usable() {
            return Err(BackendError::Inactive(target.key()));
        }
        if !same_luid(from.path.sourceInfo.adapterId, to.path.sourceInfo.adapterId) {
            return Err(BackendError::InvalidTopology(
                "this pair is on different adapters; Windows cannot share one CCD source".into(),
            ));
        }
        let mut proposed = inventory.config.clone();
        let path = proposed
            .paths
            .iter_mut()
            .find(|p| same_target(p, &to.path))
            .ok_or_else(|| BackendError::NotFound(target.key()))?;
        path.sourceInfo = from.path.sourceInfo;
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.refreshRate = from.path.targetInfo.refreshRate;
        self.apply_verified(&inventory,proposed,&[source,target],true,|after|{
            let a=after.iter().find(|d|d.id==*source);let b=after.iter().find(|d|d.id==*target);
            matches!((a,b),(Some(a),Some(b))if a.clone_group.is_some()&&a.clone_group==b.clone_group)
        })
    }
    fn extend(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        let inventory = read_inventory()?;
        let target = require_target(&inventory, id)?;
        if !target.state.usable() {
            return self.reconnect(id);
        }
        if target.state.clone_group.is_none() {
            return Ok(());
        }
        let mut proposed = inventory.config.clone();
        let mut replacement = select_free_source(&inventory, target)?;
        replacement.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        replacement.targetInfo = target.path.targetInfo;
        replacement.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        let current = target
            .state
            .current_mode
            .as_ref()
            .ok_or_else(|| BackendError::Inactive(id.key()))?;
        let right = inventory
            .targets
            .iter()
            .filter(|t| t.state.id != *id && t.state.usable())
            .map(|t| {
                t.state.position.0 + t.state.current_mode.as_ref().map_or(0, |m| m.width as i32)
            })
            .max()
            .unwrap_or(0);
        let index = proposed.modes.len() as u32;
        let mut mode = DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: replacement.sourceInfo.id,
            adapterId: replacement.sourceInfo.adapterId,
            ..Default::default()
        };
        mode.Anonymous.sourceMode = DISPLAYCONFIG_SOURCE_MODE {
            width: current.width,
            height: current.height,
            pixelFormat: pixel_format(current.bits_per_pixel),
            position: POINTL { x: right, y: 0 },
        };
        proposed.modes.push(mode);
        replacement.sourceInfo.Anonymous.modeInfoIdx = index;
        let path = proposed
            .paths
            .iter_mut()
            .find(|p| same_target(p, &target.path))
            .ok_or_else(|| BackendError::NotFound(id.key()))?;
        *path = replacement;
        self.apply_verified(&inventory, proposed, &[id], true, |after| {
            after
                .iter()
                .any(|d| d.id == *id && d.usable() && d.clone_group.is_none())
        })
    }
    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), BackendError> {
        let saved = self
            .snapshots
            .borrow()
            .iter()
            .rev()
            .find(|s| s.displays == snapshot.displays)
            .cloned()
            .ok_or_else(|| {
                BackendError::Native(
                    "native snapshot is no longer available; refusing a guessed rollback".into(),
                )
            })?;
        // PnP enable/disable is persistent independently of CCD. Restore exact
        // instances first, and never report CCD-only rollback as full recovery.
        let current_devices = devices::enumerate_devices()?;
        for before in saved.devices.iter().filter(|d| d.present && d.enabled) {
            let current = current_devices
                .iter()
                .find(|d| d.instance_id == before.instance_id);
            match current {
                Some(current) if current.present && current.enabled => {}
                Some(current) if current.present => {
                    require_device_success(devices::perform_action(
                        &before.instance_id,
                        PnpAction::Enable,
                    ))?;
                }
                _ => {
                    return Err(BackendError::DisappearedDuringRestore(
                        before.instance_id.to_string(),
                    ))
                }
            }
        }
        let live = read_inventory()?;
        for display in snapshot.displays.iter().filter(|d| d.usable()) {
            if !live
                .targets
                .iter()
                .any(|t| t.state.id == display.id && t.path.targetInfo.targetAvailable.as_bool())
            {
                return Err(BackendError::DisappearedDuringRestore(display.id.key()));
            }
        }
        if saved.database_touched {
            set_config(&saved.database, SDC_VALIDATE, false)?;
            set_config(&saved.database, SDC_APPLY | SDC_SAVE_TO_DATABASE, false)?;
            if !configs_match(&saved.database, &query_paths(QDC_DATABASE_CURRENT)?) {
                return Err(BackendError::Native(
                    "rollback did not restore the previous Windows display database".into(),
                ));
            }
        }
        set_config(&saved.config, SDC_VALIDATE, false)?;
        set_config(&saved.config, SDC_APPLY, false)?;
        let current_devices = devices::enumerate_devices()?;
        for before in saved.devices.iter().filter(|d| d.present && !d.enabled) {
            if current_devices
                .iter()
                .any(|d| d.instance_id == before.instance_id && d.present && d.enabled)
            {
                require_device_success(devices::perform_action(
                    &before.instance_id,
                    PnpAction::Disable,
                ))?;
            }
        }
        let verified_devices = devices::enumerate_devices()?;
        for before in saved.devices.iter().filter(|d| d.present) {
            if !verified_devices.iter().any(|d| {
                d.instance_id == before.instance_id && d.present && d.enabled == before.enabled
            }) {
                return Err(BackendError::Native(format!(
                    "PnP rollback was not verified for {}",
                    before.instance_id
                )));
            }
        }
        let inventory = read_inventory()?;
        let restored: Vec<_> = inventory
            .targets
            .into_iter()
            .map(|target| target.state)
            .collect();
        if !display_states_match(&snapshot.displays, &restored)
            || !configs_match(&saved.config, &inventory.config)
        {
            return Err(BackendError::Native(
                "rollback applied but Windows state did not match the snapshot".into(),
            ));
        }
        self.cached = restored;
        Ok(())
    }
}
fn require_device_success(result: PnpActionResult) -> Result<(), BackendError> {
    if result.status == PnpActionStatus::Success {
        Ok(())
    } else {
        Err(BackendError::Native(format!(
            "PnP rollback for {}: {}",
            result.instance_id, result.message
        )))
    }
}
fn unchanged_desktop(a: &DisplayState, b: &DisplayState) -> bool {
    unchanged_geometry(a, b) && a.clone_group == b.clone_group
}
fn unchanged_geometry(a: &DisplayState, b: &DisplayState) -> bool {
    a.id == b.id
        && a.connection == b.connection
        && a.enabled == b.enabled
        && a.current_mode == b.current_mode
        && a.position == b.position
        && a.primary == b.primary
}
fn verify_inventory_matches(before: &Inventory, after: &Inventory) -> Result<(), NativeError> {
    if before.targets.len() != after.targets.len()
        || !before.targets.iter().all(|expected| {
            after
                .targets
                .iter()
                .any(|actual| unchanged_desktop(&expected.state, &actual.state))
        })
        || !configs_match(&before.config, &after.config)
    {
        return Err(NativeError(
            "fresh Windows display state does not match the saved configuration".into(),
        ));
    }
    Ok(())
}
fn display_states_match(before: &[DisplayState], after: &[DisplayState]) -> bool {
    before.len() == after.len()
        && before.iter().all(|expected| {
            after
                .iter()
                .any(|actual| unchanged_desktop(expected, actual))
        })
}
fn same_refresh(a: DISPLAYCONFIG_RATIONAL, b: DISPLAYCONFIG_RATIONAL) -> bool {
    if a.Numerator == b.Numerator && a.Denominator == b.Denominator {
        return true;
    }
    a.Denominator != 0
        && b.Denominator != 0
        && u64::from(a.Numerator) * u64::from(b.Denominator)
            == u64::from(b.Numerator) * u64::from(a.Denominator)
}
fn source_mode(
    config: &NativeConfig,
    path: &DISPLAYCONFIG_PATH_INFO,
) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
    let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let mode = config.modes.get(index as usize)?;
    if mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
        && mode.id == path.sourceInfo.id
        && same_luid(mode.adapterId, path.sourceInfo.adapterId)
    {
        Some(unsafe { mode.Anonymous.sourceMode })
    } else {
        None
    }
}
/// Compare meaningful settings, never mode-array indices or volatile statuses.
/// QueryDisplayConfig may reorder the mode records when reading the database.
fn configs_match(expected: &NativeConfig, actual: &NativeConfig) -> bool {
    expected.paths.len() == actual.paths.len()
        && expected.paths.iter().all(|path| {
            actual.paths.iter().any(|other| {
                if !same_target(path, other)
                    || !same_source(path, other)
                    || path.targetInfo.rotation != other.targetInfo.rotation
                    || path.targetInfo.scaling != other.targetInfo.scaling
                    || !same_refresh(path.targetInfo.refreshRate, other.targetInfo.refreshRate)
                {
                    return false;
                }
                match (source_mode(expected, path), source_mode(actual, other)) {
                    (Some(a), Some(b)) => {
                        a.width == b.width
                            && a.height == b.height
                            && a.pixelFormat == b.pixelFormat
                            && a.position.x == b.position.x
                            && a.position.y == b.position.y
                    }
                    _ => false,
                }
            })
        })
}
fn require_target<'a>(
    inventory: &'a Inventory,
    id: &DisplayId,
) -> Result<&'a LiveTarget, BackendError> {
    inventory
        .targets
        .iter()
        .find(|t| t.state.id == *id)
        .ok_or_else(|| BackendError::NotFound(id.key()))
}
fn same_luid(a: LUID, b: LUID) -> bool {
    a.LowPart == b.LowPart && a.HighPart == b.HighPart
}
fn same_source(a: &DISPLAYCONFIG_PATH_INFO, b: &DISPLAYCONFIG_PATH_INFO) -> bool {
    same_luid(a.sourceInfo.adapterId, b.sourceInfo.adapterId) && a.sourceInfo.id == b.sourceInfo.id
}
fn same_target(a: &DISPLAYCONFIG_PATH_INFO, b: &DISPLAYCONFIG_PATH_INFO) -> bool {
    same_luid(a.targetInfo.adapterId, b.targetInfo.adapterId) && a.targetInfo.id == b.targetInfo.id
}
fn active(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0
}
pub(crate) fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
pub(crate) fn from_wide(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|c| *c == 0).unwrap_or(value.len())])
}
fn error_code(operation: &str, code: u32) -> NativeError {
    NativeError(format!(
        "{operation}: {} (Win32 {code})",
        WinError::from(WIN32_ERROR(code))
    ))
}
fn set_config(
    config: &NativeConfig,
    flags: SET_DISPLAY_CONFIG_FLAGS,
    allow: bool,
) -> Result<(), NativeError> {
    if config.paths.is_empty() {
        return Err(NativeError("refusing an empty active topology".into()));
    }
    let flags = flags
        | SDC_USE_SUPPLIED_DISPLAY_CONFIG
        | if allow {
            SDC_ALLOW_CHANGES
        } else {
            SET_DISPLAY_CONFIG_FLAGS(0)
        };
    let code = unsafe { SetDisplayConfig(Some(&config.paths), Some(&config.modes), flags) };
    if code == 0 {
        Ok(())
    } else {
        Err(error_code("SetDisplayConfig", code as u32))
    }
}
fn query_paths(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<NativeConfig, NativeError> {
    // Hot-plug changes both buffer counts. Retry reads, never replay writes.
    for _ in 0..5 {
        let (mut paths_count, mut modes_count) = (0, 0);
        unsafe {
            GetDisplayConfigBufferSizes(flags, &mut paths_count, &mut modes_count).ok()?;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes_count as usize];
        let mut topology = DISPLAYCONFIG_TOPOLOGY_ID(0);
        let result = unsafe {
            QueryDisplayConfig(
                flags,
                &mut paths_count,
                paths.as_mut_ptr(),
                &mut modes_count,
                modes.as_mut_ptr(),
                if flags == QDC_DATABASE_CURRENT {
                    Some(&mut topology)
                } else {
                    None
                },
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        result.ok()?;
        paths.truncate(paths_count as usize);
        modes.truncate(modes_count as usize);
        return Ok(NativeConfig { paths, modes });
    }
    Err(NativeError(
        "display topology kept changing during discovery; refresh again".into(),
    ))
}
pub fn query_active_paths(
) -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>), NativeError> {
    let config = query_paths(QDC_ONLY_ACTIVE_PATHS)?;
    Ok((config.paths, config.modes))
}
pub fn query_device_info(header: &mut DISPLAYCONFIG_DEVICE_INFO_HEADER) -> Result<(), NativeError> {
    let code = unsafe { DisplayConfigGetDeviceInfo(header) };
    if code == 0 {
        Ok(())
    } else {
        Err(error_code("DisplayConfigGetDeviceInfo", code as u32))
    }
}
fn header(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    size: usize,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    }
}
fn read_inventory() -> Result<Inventory, NativeError> {
    let all = query_paths(QDC_ALL_PATHS)?;
    let pnp = devices::enumerate_devices()?;
    let mut selected: BTreeMap<(i32, u32, u32), DISPLAYCONFIG_PATH_INFO> = BTreeMap::new();
    for path in &all.paths {
        let key = (
            path.targetInfo.adapterId.HighPart,
            path.targetInfo.adapterId.LowPart,
            path.targetInfo.id,
        );
        let prior = selected.get(&key);
        if prior.is_none()
            || (active(path) && !prior.is_some_and(active))
            || (!prior.is_some_and(active) && path.targetInfo.targetAvailable.as_bool())
        {
            selected.insert(key, *path);
        }
    }
    let mut targets = Vec::new();
    for path in selected.values() {
        let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
                path.targetInfo.adapterId,
                path.targetInfo.id,
            ),
            ..Default::default()
        };
        if query_device_info(&mut name.header).is_err() {
            continue;
        }
        let physical = from_wide(&name.monitorDevicePath);
        if physical.is_empty() {
            continue;
        }
        let mut adapter = DISPLAYCONFIG_ADAPTER_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
                size_of::<DISPLAYCONFIG_ADAPTER_NAME>(),
                path.targetInfo.adapterId,
                0,
            ),
            ..Default::default()
        };
        query_device_info(&mut adapter.header)?;
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                path.sourceInfo.adapterId,
                path.sourceInfo.id,
            ),
            ..Default::default()
        };
        query_device_info(&mut source.header)?;
        let gdi_name = from_wide(&source.viewGdiDeviceName);
        let pnp_id = devices::instance_for_interface(&physical).unwrap_or_default();
        let device = pnp
            .iter()
            .find(|d| d.instance_id.as_ref().eq_ignore_ascii_case(&pnp_id));
        let is_active = active(path);
        let connection = if device.is_some_and(|d| !d.present) {
            ConnectionState::PhysicallyAbsent
        } else if device.is_some_and(|d| !d.enabled) {
            ConnectionState::Disabled
        } else if is_active {
            ConnectionState::Active
        } else if path.targetInfo.targetAvailable.as_bool() {
            ConnectionState::SoftwareDisconnected
        } else {
            ConnectionState::PhysicallyAbsent
        };
        let source_mode = unsafe {
            all.modes
                .get(path.sourceInfo.Anonymous.modeInfoIdx as usize)
                .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
                .map(|m| m.Anonymous.sourceMode)
        };
        let mut current = if is_active {
            current_gdi(&gdi_name).map(|dm| mode_from_gdi(&dm))
        } else {
            None
        };
        if let (Some(mode), Some(source)) = (&mut current, source_mode) {
            mode.width = source.width;
            mode.height = source.height;
            if path.targetInfo.refreshRate.Denominator != 0 {
                mode.refresh_millihz = ((path.targetInfo.refreshRate.Numerator as u64 * 1000)
                    / path.targetInfo.refreshRate.Denominator as u64)
                    as u32;
            }
        }
        let mut modes: Vec<_> = enum_modes(&gdi_name).iter().map(mode_from_gdi).collect();
        if let Some(mode) = &current {
            modes.push(mode.clone());
        }
        modes.sort_by_key(|m| (m.width, m.height, m.refresh_millihz, m.bits_per_pixel));
        modes.dedup();
        let position = source_mode.map_or((0, 0), |m| (m.position.x, m.position.y));
        let cloned = is_active
            && all.paths.iter().any(|other| {
                active(other) && !same_target(path, other) && same_source(path, other)
            });
        let clone_group = cloned.then(|| {
            format!(
                "{:08x}:{:08x}/source:{}",
                path.sourceInfo.adapterId.HighPart,
                path.sourceInfo.adapterId.LowPart,
                path.sourceInfo.id
            )
        });
        let friendly = from_wide(&name.monitorFriendlyDeviceName);
        targets.push(LiveTarget {
            state: DisplayState {
                id: DisplayId {
                    adapter: AdapterId::from(from_wide(&adapter.adapterDevicePath).to_uppercase()),
                    path: DisplayPathId::from(format!("target:{}", path.targetInfo.id)),
                    physical: PhysicalTargetId::from(physical.to_uppercase()),
                    pnp: PnpInstanceId::from(pnp_id.to_uppercase()),
                },
                name: if friendly.is_empty() {
                    gdi_name.clone()
                } else {
                    friendly
                },
                primary: is_active && gdi_primary(&gdi_name),
                connection,
                current_mode: current,
                supported_modes: modes,
                position,
                enabled: is_active,
                clone_group,
            },
            path: *path,
            gdi_name,
        });
    }
    if all
        .paths
        .iter()
        .filter(|p| active(p))
        .any(|path| !targets.iter().any(|t| same_target(path, &t.path)))
    {
        return Err(NativeError("one or more active Windows display targets could not be identified; no write is permitted".into()));
    }
    if all.paths.iter().any(active) && !targets.iter().any(|t| t.state.usable()) {
        return Err(NativeError(
            "active display identity could not be resolved; no write is permitted".into(),
        ));
    }
    Ok(Inventory {
        config: NativeConfig {
            paths: all.paths.into_iter().filter(active).collect(),
            modes: all.modes,
        },
        targets,
        devices: pnp,
    })
}
fn current_gdi(name: &str) -> Option<DEVMODEW> {
    let name = wide(name);
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(name.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
        .as_bool()
        .then_some(mode)
    }
}
fn gdi_primary(name: &str) -> bool {
    for index in 0..256 {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0).as_bool() } {
            break;
        }
        if from_wide(&device.DeviceName).eq_ignore_ascii_case(name) {
            return device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0;
        }
    }
    false
}
fn enum_modes(name: &str) -> Vec<DEVMODEW> {
    let name = wide(name);
    let mut modes = Vec::new();
    for index in 0..10000 {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(index),
                &mut mode,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
            .as_bool()
        } {
            break;
        }
        if mode.dmPelsWidth > 0 && mode.dmPelsHeight > 0 {
            modes.push(mode);
        }
    }
    modes
}
fn mode_from_gdi(mode: &DEVMODEW) -> Mode {
    Mode::new(
        mode.dmPelsWidth,
        mode.dmPelsHeight,
        mode.dmDisplayFrequency,
        mode.dmBitsPerPel as u16,
    )
}
fn mode_matches(a: &Mode, b: &Mode) -> bool {
    a.width == b.width
        && a.height == b.height
        && a.bits_per_pixel == b.bits_per_pixel
        && a.refresh_millihz.abs_diff(b.refresh_millihz) < 1000
}
fn pixel_format(bpp: u16) -> DISPLAYCONFIG_PIXELFORMAT {
    match bpp {
        8 => DISPLAYCONFIG_PIXELFORMAT_8BPP,
        16 => DISPLAYCONFIG_PIXELFORMAT_16BPP,
        24 => DISPLAYCONFIG_PIXELFORMAT_24BPP,
        _ => DISPLAYCONFIG_PIXELFORMAT_32BPP,
    }
}
fn select_free_source(
    inventory: &Inventory,
    target: &LiveTarget,
) -> Result<DISPLAYCONFIG_PATH_INFO, BackendError> {
    let all = query_paths(QDC_ALL_PATHS)?;
    all.paths
        .into_iter()
        .find(|p| {
            same_target(p, &target.path)
                && !inventory
                    .config
                    .paths
                    .iter()
                    .any(|used| same_source(p, used))
        })
        .ok_or_else(|| {
            BackendError::InvalidTopology(
                "no unused Windows display source is available for this target".into(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> NativeConfig {
        let adapter = LUID {
            LowPart: 1,
            HighPart: 0,
        };
        let mut paths = Vec::new();
        let mut modes = Vec::new();
        for index in 0..2 {
            let mut path = DISPLAYCONFIG_PATH_INFO {
                flags: DISPLAYCONFIG_PATH_ACTIVE,
                ..Default::default()
            };
            path.sourceInfo.adapterId = adapter;
            path.sourceInfo.id = index;
            path.sourceInfo.Anonymous.modeInfoIdx = index;
            path.targetInfo.adapterId = adapter;
            path.targetInfo.id = index + 10;
            path.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
                Numerator: 60000,
                Denominator: 1000,
            };
            let mut mode = DISPLAYCONFIG_MODE_INFO {
                infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
                id: index,
                adapterId: adapter,
                ..Default::default()
            };
            mode.Anonymous.sourceMode = DISPLAYCONFIG_SOURCE_MODE {
                width: 1920,
                height: 1080,
                pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                position: POINTL {
                    x: index as i32 * 1920,
                    y: 0,
                },
            };
            paths.push(path);
            modes.push(mode);
        }
        NativeConfig { paths, modes }
    }

    #[test]
    fn configuration_verification_ignores_record_order_and_equivalent_refresh() {
        let original = config();
        let mut reordered = original.clone();
        reordered.modes.reverse();
        for path in &mut reordered.paths {
            path.sourceInfo.Anonymous.modeInfoIdx =
                1 - unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
            path.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            };
        }
        reordered.paths.reverse();
        assert!(configs_match(&original, &reordered));
    }

    #[test]
    fn configuration_verification_rejects_wrong_source_or_missing_target() {
        let original = config();
        let mut changed = original.clone();
        changed.paths[1].sourceInfo = original.paths[0].sourceInfo;
        assert!(!configs_match(&original, &changed));
        changed = original.clone();
        changed.paths.pop();
        assert!(!configs_match(&original, &changed));
    }

    #[test]
    fn configuration_verification_rejects_position_and_mode_changes() {
        let original = config();
        let mut changed = original.clone();
        unsafe {
            changed.modes[1].Anonymous.sourceMode.position.x -= 100;
        }
        assert!(!configs_match(&original, &changed));
        changed = original.clone();
        changed.modes[1].Anonymous.sourceMode.width = 1280;
        assert!(!configs_match(&original, &changed));
        changed = original.clone();
        changed.paths[1].targetInfo.refreshRate.Numerator = 59940;
        assert!(!configs_match(&original, &changed));
    }
}
