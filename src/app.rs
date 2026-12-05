//! Application workflows. All Windows calls run on one worker, never the UI thread.
use displaymaster::*;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(all(windows, feature = "windows-integration"))]
use displaymaster::windows_backend::{PnpAction, WindowsBackend};

pub enum Backend {
    Demo(FakeBackend),
    #[cfg(all(windows, feature = "windows-integration"))]
    Windows(WindowsBackend),
}

macro_rules! delegate {
    ($self:ident, $method:ident $(, $arg:expr)*) => { match $self {
        Self::Demo(b) => DisplayBackend::$method(b $(, $arg)*),
        #[cfg(all(windows, feature = "windows-integration"))]
        Self::Windows(b) => DisplayBackend::$method(b $(, $arg)*),
    }};
}

impl DisplayBackend for Backend {
    fn enumerate(&self) -> Vec<DisplayState> {
        delegate!(self, enumerate)
    }
    fn snapshot(&self) -> Snapshot {
        delegate!(self, snapshot)
    }
    fn try_enumerate(&self) -> Result<Vec<DisplayState>, BackendError> {
        delegate!(self, try_enumerate)
    }
    fn try_snapshot(&self) -> Result<Snapshot, BackendError> {
        delegate!(self, try_snapshot)
    }
    fn verify_snapshot(&self, snapshot: &Snapshot) -> Result<(), BackendError> {
        delegate!(self, verify_snapshot, snapshot)
    }
    fn set_mode(&mut self, id: &DisplayId, mode: &Mode) -> Result<(), BackendError> {
        delegate!(self, set_mode, id, mode)
    }
    fn set_monitor_action(
        &mut self,
        id: &DisplayId,
        action: MonitorAction,
    ) -> Result<(), BackendError> {
        delegate!(self, set_monitor_action, id, action)
    }
    fn set_primary(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        delegate!(self, set_primary, id)
    }
    fn clone_pair(&mut self, source: &DisplayId, target: &DisplayId) -> Result<(), BackendError> {
        delegate!(self, clone_pair, source, target)
    }
    fn extend(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        delegate!(self, extend, id)
    }
    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), BackendError> {
        delegate!(self, restore, snapshot)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub instance: String,
    pub name: String,
    pub present: bool,
    pub enabled: bool,
    pub details: String,
}

impl Backend {
    pub fn open(demo: bool) -> Result<Self, String> {
        if demo {
            return Ok(Self::Demo(sample_backend()));
        }
        #[cfg(all(windows, feature = "windows-integration"))]
        {
            WindowsBackend::discover()
                .map(Self::Windows)
                .map_err(|e| e.to_string())
        }
        #[cfg(not(all(windows, feature = "windows-integration")))]
        {
            Err("Live discovery requires Windows and the windows-integration feature. Select --demo explicitly for simulated devices.".into())
        }
    }
    fn refresh(&mut self) -> Result<(), String> {
        match self {
            Self::Demo(_) => Ok(()),
            #[cfg(all(windows, feature = "windows-integration"))]
            Self::Windows(b) => b.refresh().map_err(|e| e.to_string()),
        }
    }
    fn devices(&self) -> Result<Vec<Device>, String> {
        match self {
            Self::Demo(b) => Ok(b
                .enumerate()
                .into_iter()
                .map(|d| Device {
                    instance: d.id.pnp.to_string(),
                    name: d.name,
                    present: d.connection != ConnectionState::PhysicallyAbsent,
                    enabled: d.enabled,
                    details: "Simulated PnP instance".into(),
                })
                .collect()),
            #[cfg(all(windows, feature = "windows-integration"))]
            Self::Windows(b) => b
                .devices()
                .map(|items| {
                    items
                        .into_iter()
                        .map(|d| Device {
                            instance: d.instance_id.to_string(),
                            name: d.name,
                            present: d.present,
                            enabled: d.enabled,
                            details: format!("Problem code: {:?}", d.problem_code),
                        })
                        .collect()
                })
                .map_err(|e| e.to_string()),
        }
    }
    fn disconnect(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        match self {
            Self::Demo(b) => b.set_monitor_action(id, MonitorAction::Disable),
            #[cfg(all(windows, feature = "windows-integration"))]
            Self::Windows(b) => b.disconnect(id),
        }
    }
    fn reconnect(&mut self, id: &DisplayId) -> Result<(), BackendError> {
        match self {
            Self::Demo(b) => b.set_monitor_action(id, MonitorAction::Enable),
            #[cfg(all(windows, feature = "windows-integration"))]
            Self::Windows(b) => b.reconnect(id),
        }
    }
    fn persist(&mut self) -> Result<(), String> {
        match self {
            Self::Demo(_) => Ok(()),
            #[cfg(all(windows, feature = "windows-integration"))]
            Self::Windows(b) => b.persist().map_err(|e| e.to_string()),
        }
    }
    fn device_command(&mut self, instance: &str, action: &str) -> OperationOutcome {
        #[cfg(all(windows, feature = "windows-integration"))]
        if let Self::Windows(b) = self {
            let action = match action {
                "enable" => PnpAction::Enable,
                "disable" => PnpAction::Disable,
                "remove" => PnpAction::RemoveGhost,
                _ => return failure("Unknown device action"),
            };
            let result = b.device_action(&PnpInstanceId::from(instance), action);
            // The adapter returns a verified result, including cancellation and restart requirements.
            return match result.status {
                displaymaster::windows_backend::PnpActionStatus::Success => {
                    OperationOutcome::success(vec![format!("{}: {}", instance, result.message)])
                }
                displaymaster::windows_backend::PnpActionStatus::RequiresRestart => {
                    OperationOutcome::failure(
                        OperationStatus::PartialSuccess,
                        vec![format!("{instance}: device operation submitted to Windows")],
                        vec![format!("{instance}: restart required: {}", result.message)],
                        vec![],
                    )
                }
                _ => failure(format!(
                    "{}: {:?}: {}",
                    instance, result.status, result.message
                )),
            };
        }
        let target = self
            .enumerate()
            .into_iter()
            .find(|d| d.id.pnp.as_ref() == instance);
        match (target, action) {
            (Some(d), "enable") => one_result(
                instance,
                self.set_monitor_action(&d.id, MonitorAction::Enable),
            ),
            (Some(d), "disable") => one_result(
                instance,
                self.set_monitor_action(&d.id, MonitorAction::Disable),
            ),
            _ => failure("Ghost removal is unavailable in demo mode"),
        }
    }
}

pub fn sample_backend() -> FakeBackend {
    let mode = Mode::new(1920, 1080, 60, 32);
    FakeBackend::new(
        [("A", 0), ("B", 1920), ("C", 3840)]
            .into_iter()
            .map(|(name, x)| DisplayState {
                id: DisplayId {
                    adapter: "demo-adapter".into(),
                    path: name.into(),
                    physical: name.into(),
                    pnp: name.into(),
                },
                name: format!("Demo monitor {name}"),
                primary: x == 0,
                connection: ConnectionState::Active,
                current_mode: Some(mode.clone()),
                supported_modes: vec![mode.clone(), Mode::new(2560, 1440, 144, 32)],
                position: (x, 0),
                enabled: true,
                clone_group: None,
            })
            .collect(),
    )
}

pub fn failure(message: impl Into<String>) -> OperationOutcome {
    OperationOutcome::failure(
        OperationStatus::Failure,
        vec![],
        vec![message.into()],
        vec![],
    )
}
fn mode_description(mode: &Mode) -> String {
    format!(
        "{}×{} @ {:.3} Hz / {} bpp",
        mode.width,
        mode.height,
        mode.refresh_hz(),
        mode.bits_per_pixel
    )
}
fn one_result(label: &str, result: Result<(), BackendError>) -> OperationOutcome {
    match result {
        Ok(()) => OperationOutcome::success(vec![label.into()]),
        Err(e) => failure(format!("{label}: {e}")),
    }
}
pub fn outcome_text(outcome: &OperationOutcome) -> String {
    let mut text = format!("{:?}", outcome.status);
    for (prefix, items) in [
        ("Applied", &outcome.applied),
        ("Error", &outcome.errors),
        ("Restore error", &outcome.rollback_errors),
    ] {
        for item in items {
            text.push_str(&format!("\n{prefix}: {item}"));
        }
    }
    text
}

pub enum Command {
    Refresh,
    Select(String),
    ApplyMode(String, Mode),
    Topology(String, String),
    Clone(String, String),
    Keep(OperationId),
    Revert(OperationId),
    ShowProfiles,
    LoadProfile(String),
    NewProfile,
    SaveProfile(String, String, Mode),
    DeleteProfile,
    ApplyProfile,
    EditAction(String, i32),
    SelectDevice(String),
    DeviceAction(String, String),
    RequestClose,
    AcknowledgeRestoreFailure,
    Shutdown,
}

#[derive(Clone, Serialize)]
pub struct View {
    pub demo: bool,
    pub displays: Vec<DisplayState>,
    pub devices: Vec<Device>,
    pub selected: Option<DisplayId>,
    pub selected_mode: Option<Mode>,
    pub status: String,
    pub pending_id: String,
    pub pending_seconds: u64,
    pub profile_names: Vec<String>,
    pub profile_ids: Vec<String>,
    pub profile_index: i32,
    pub draft_name: String,
    pub draft_revision: u64,
    pub draft_actions: BTreeMap<String, MonitorAction>,
    pub profile_preview: String,
    pub profiles_writable: bool,
    pub device_index: i32,
    pub selected_device: Option<String>,
    pub device_revision: u64,
    pub close_ready: bool,
    pub restore_failure: bool,
    pub mutations_dispatched: u64,
}

pub struct App {
    pub backend: Result<Backend, String>,
    pub lifecycle: OperationController,
    demo: bool,
    displays: Vec<DisplayState>,
    devices: Vec<Device>,
    selected: Option<DisplayId>,
    selection_initialized: bool,
    selected_mode: Option<Mode>,
    status: String,
    profiles_path: PathBuf,
    store: Option<ProfileStore>,
    store_error: Option<String>,
    editing_profile: Option<String>,
    draft_name: String,
    draft_actions: BTreeMap<String, MonitorAction>,
    draft_revision: u64,
    selected_device: Option<String>,
    device_revision: u64,
    close_ready: bool,
    last_restore_failure: Option<String>,
    mutations_dispatched: u64,
    #[cfg(test)]
    keep_persist_attempts: u64,
}

impl App {
    pub fn new(demo: bool, profiles_path: PathBuf) -> Self {
        let mut app = Self {
            backend: Backend::open(demo),
            lifecycle: OperationController::default(),
            demo,
            displays: vec![],
            devices: vec![],
            selected: None,
            selection_initialized: false,
            selected_mode: None,
            status: "Read-only discovery".into(),
            profiles_path,
            store: None,
            store_error: None,
            editing_profile: None,
            draft_name: String::new(),
            draft_actions: BTreeMap::new(),
            selected_device: None,
            device_revision: 0,
            close_ready: false,
            last_restore_failure: None,
            mutations_dispatched: 0,
            #[cfg(test)]
            keep_persist_attempts: 0,
            draft_revision: 0,
        };
        app.reload_profiles();
        app.refresh();
        app
    }
    fn reload_profiles(&mut self) {
        let result = load_profiles(&self.profiles_path);
        match result {
            Ok(store) => {
                self.store = Some(store);
                self.store_error = None;
            }
            Err(e) => {
                self.store = None;
                self.store_error = Some(e.to_string());
            }
        }
    }
    fn refresh(&mut self) {
        self.device_revision = self.device_revision.wrapping_add(1);
        let result = self
            .backend
            .as_mut()
            .map_err(|e| e.clone())
            .and_then(|backend| {
                backend.refresh()?;
                backend.try_enumerate().map_err(|e| e.to_string())
            });
        match result {
            Ok(displays) => {
                self.displays = displays;
                if !self.selection_initialized {
                    self.selected = self
                        .displays
                        .iter()
                        .find(|d| d.primary)
                        .or_else(|| self.displays.first())
                        .map(|d| d.id.clone());
                    self.selection_initialized = true;
                }
                if !self
                    .displays
                    .iter()
                    .any(|d| Some(&d.id) == self.selected.as_ref())
                {
                    self.selected = None;
                    self.selected_mode = None;
                }
                if self.selected_mode.is_none() {
                    self.selected_mode =
                        self.selected_display().and_then(|d| d.current_mode.clone());
                }
                self.devices = match self
                    .backend
                    .as_ref()
                    .map_err(|e| e.clone())
                    .and_then(Backend::devices)
                {
                    Ok(items) => items,
                    Err(e) => {
                        self.status
                            .push_str(&format!("\nDevice discovery failed: {e}"));
                        vec![]
                    }
                };
                self.selected_device = self.selected_device.as_deref().and_then(|selected| {
                    let mut matches = self
                        .devices
                        .iter()
                        .filter(|device| device.instance.eq_ignore_ascii_case(selected));
                    let exact = matches.next()?;
                    matches.next().is_none().then(|| exact.instance.clone())
                });
            }
            Err(error) => {
                self.displays.clear();
                self.devices.clear();
                self.selected_device = None;
                self.selected = None;
                self.selected_mode = None;
                self.status = format!("Discovery failed; writes are unavailable: {error}");
            }
        }
    }
    fn selected_display(&self) -> Option<&DisplayState> {
        self.displays
            .iter()
            .find(|d| Some(&d.id) == self.selected.as_ref())
    }
    fn target(&self, key: &str) -> Result<DisplayId, String> {
        self.displays
            .iter()
            .find(|d| d.id.key() == key)
            .map(|d| d.id.clone())
            .ok_or_else(|| {
                "Selected target is missing; Refresh and select its exact identity.".into()
            })
    }
    fn run<F>(&mut self, operation: F)
    where
        F: FnOnce(&mut Backend) -> OperationOutcome,
    {
        if self.displays.is_empty() {
            self.status = "No verified display state; operation refused".into();
            return;
        }
        match self.backend.as_mut() {
            Ok(backend) => {
                let dispatched = &mut self.mutations_dispatched;
                match self.lifecycle.begin(backend, Instant::now(), |b| {
                    *dispatched += 1;
                    operation(b)
                }) {
                    Ok(started) => self.status = outcome_text(&started.outcome),
                    Err(e) => self.status = e.to_string(),
                }
            }
            Err(e) => self.status = e.clone(),
        }
        self.refresh();
    }
    fn transition(&mut self, transition: LifecycleTransition) {
        match transition {
            LifecycleTransition::Ignored { .. } | LifecycleTransition::NotDue { .. } => return,
            LifecycleTransition::Kept { outcome, .. } => {
                self.last_restore_failure = None;
                self.status = format!("Changes kept.\n{}", outcome_text(&outcome))
            }
            LifecycleTransition::Restored { outcome, .. } => {
                self.last_restore_failure = None;
                self.status = format!(
                    "Previous configuration restored and verified.\n{}",
                    outcome_text(&outcome)
                )
            }
            LifecycleTransition::RestoreFailed { outcome, .. } => {
                self.status = format!(
                    "RESTORE FAILED — inspect the current display state.\n{}",
                    outcome_text(&outcome)
                );
                self.last_restore_failure = Some(self.status.clone());
            }
        }
        self.refresh();
    }
    pub fn tick(&mut self) {
        if let Some(id) = self
            .lifecycle
            .pending()
            .filter(|p| Instant::now() >= p.deadline)
            .map(|p| p.id)
        {
            if let Ok(backend) = &mut self.backend {
                let transition = self.lifecycle.timeout(backend, id, Instant::now());
                self.transition(transition);
            }
        }
    }
    pub fn execute(&mut self, command: Command) -> bool {
        if self.close_ready && !matches!(&command, Command::Shutdown) {
            return true;
        }
        // A queued command must never outrun an expired confirmation deadline.
        self.tick();
        // Validate against a fresh Windows query in every backend mutation. The controller
        // refuses overlapping commands before executing their closures.
        match command {
            Command::Refresh => {
                if self.backend.is_err() {
                    self.backend = Backend::open(self.demo);
                }
                self.status = "Read-only Windows state refreshed".into();
                self.refresh();
            }
            Command::Select(key) => {
                self.selected = self.target(&key).ok();
                self.selected_mode = self.selected_display().and_then(|d| d.current_mode.clone());
            }
            Command::ApplyMode(key, mode) => match self.target(&key) {
                Ok(id) => {
                    let current = self.displays.iter().find(|d| d.id == id);
                    let description = format!(
                        "{} · {}: {} → {}",
                        current.map_or("Display", |d| d.name.as_str()),
                        id.key(),
                        current
                            .and_then(|d| d.current_mode.as_ref())
                            .map(mode_description)
                            .unwrap_or_else(|| "No active mode".into()),
                        mode_description(&mode),
                    );
                    self.selected_mode = Some(mode.clone());
                    self.run(move |b| one_result(&description, b.set_mode(&id, &mode)));
                }
                Err(e) => self.status = e,
            },
            Command::Topology(key, action) => match self.target(&key) {
                Ok(id) => self.run(move |b| {
                    let result = match action.as_str() {
                        "primary" => b.set_primary(&id),
                        "extend" => b.extend(&id),
                        "disconnect" => b.disconnect(&id),
                        "reconnect" => b.reconnect(&id),
                        _ => Err(BackendError::InvalidTopology(action.clone())),
                    };
                    one_result(&format!("{action}: {}", id.key()), result)
                }),
                Err(e) => self.status = e,
            },
            Command::Clone(source, target) => match (self.target(&source), self.target(&target)) {
                (Ok(source), Ok(target)) => self.run(move |b| {
                    one_result(
                        &format!("Clone pair: {} → {}", source.key(), target.key()),
                        b.clone_pair(&source, &target),
                    )
                }),
                _ => self.status = "Clone requires two present targets".into(),
            },
            Command::Keep(id) => {
                if self
                    .lifecycle
                    .pending()
                    .is_some_and(|p| p.id == id && Instant::now() < p.deadline)
                {
                    #[cfg(test)]
                    {
                        self.keep_persist_attempts += 1;
                    }
                    match self
                        .backend
                        .as_mut()
                        .map_err(|e| e.clone())
                        .and_then(Backend::persist)
                    {
                        Ok(()) => {
                            let transition = self.lifecycle.confirm(id);
                            self.transition(transition);
                        }
                        Err(e) => {
                            self.status =
                                format!("Keep failed; change is still pending and will revert: {e}")
                        }
                    }
                }
            }
            Command::Revert(id) => {
                if let Ok(backend) = &mut self.backend {
                    let transition = self.lifecycle.revert(backend, id);
                    self.transition(transition);
                }
            }
            Command::ShowProfiles => self.reload_profiles(),
            Command::NewProfile => {
                self.editing_profile = None;
                self.draft_name.clear();
                self.draft_actions.clear();
                self.draft_revision += 1;
            }
            Command::LoadProfile(id) => self.load_profile(&id),
            Command::SaveProfile(key, name, mode) => self.save_profile(&key, name, mode),
            Command::DeleteProfile => self.delete_profile(),
            Command::ApplyProfile => self.apply_saved_profile(),
            Command::EditAction(instance, index) => {
                let action = match index {
                    1 => MonitorAction::Enable,
                    2 => MonitorAction::Disable,
                    _ => MonitorAction::None,
                };
                self.draft_actions
                    .retain(|id, _| !id.eq_ignore_ascii_case(&instance));
                if action != MonitorAction::None {
                    self.draft_actions.insert(instance, action);
                }
            }
            Command::SelectDevice(instance) => {
                let mut matches = self
                    .devices
                    .iter()
                    .filter(|device| device.instance.eq_ignore_ascii_case(&instance));
                self.selected_device = matches
                    .next()
                    .and_then(|device| matches.next().is_none().then(|| device.instance.clone()));
            }
            Command::DeviceAction(instance, action) => {
                if self.lifecycle.pending().is_some() {
                    self.status = "Keep or Revert the pending operation first".into();
                } else if !self.devices.iter().any(|d| d.instance == instance) {
                    self.status = "Device disappeared; Refresh before retrying".into();
                } else if action == "remove" {
                    if let Ok(b) = &mut self.backend {
                        self.mutations_dispatched += 1;
                        self.status = outcome_text(&b.device_command(&instance, &action));
                        self.refresh();
                    }
                } else {
                    self.run(move |b| b.device_command(&instance, &action));
                }
            }
            Command::RequestClose => {
                if let Some(id) = self.lifecycle.pending().map(|pending| pending.id) {
                    if let Ok(backend) = &mut self.backend {
                        let transition = self.lifecycle.revert(backend, id);
                        self.close_ready =
                            matches!(&transition, LifecycleTransition::Restored { .. });
                        self.transition(transition);
                    }
                } else if let Some(error) = &self.last_restore_failure {
                    self.status = error.clone();
                } else {
                    self.close_ready = true;
                }
            }
            Command::AcknowledgeRestoreFailure => {
                if let Some(error) = self.last_restore_failure.take() {
                    self.status = format!(
                        "Failure acknowledged; restoration was not verified. Inspect the current Windows display state before continuing.\n{error}"
                    );
                }
            }
            Command::Shutdown => {
                if let Some(id) = self.lifecycle.pending().map(|p| p.id) {
                    if let Ok(b) = &mut self.backend {
                        let transition = self.lifecycle.revert(b, id);
                        self.transition(transition);
                    }
                }
                return false;
            }
        }
        true
    }
    fn profile(&self) -> Option<&Profile> {
        self.store
            .as_ref()?
            .profiles
            .iter()
            .find(|p| Some(&p.id) == self.editing_profile.as_ref())
    }
    fn load_profile(&mut self, id: &str) {
        let profile = self.store.as_ref().and_then(|store| {
            let mut matches = store.profiles.iter().filter(|profile| profile.id == id);
            let profile = matches.next()?;
            matches.next().is_none().then(|| profile.clone())
        });
        if let Some(profile) = profile {
            self.draft_revision += 1;
            self.editing_profile = Some(profile.id.clone());
            self.draft_name = profile.name.clone();
            self.draft_actions = profile.monitor_actions.clone();
            match resolve_target(&profile, &self.displays) {
                TargetResolution::Resolved(id) => {
                    self.selected = Some(id);
                    self.selected_mode = Some(profile.mode);
                }
                _ => {
                    self.selected = None;
                    self.selected_mode = None;
                    self.status="Saved target is missing or ambiguous. Select an exact target on Displays, then save the edited profile.".into();
                }
            }
        } else {
            self.editing_profile = None;
            self.draft_name.clear();
            self.draft_actions.clear();
            self.draft_revision += 1;
            self.status =
                "The selected profile identity is missing or ambiguous; select it again after reload."
                    .into();
        }
    }
    fn save_profile(&mut self, key: &str, name: String, mode: Mode) {
        if name.trim().is_empty() {
            self.status = "Enter a profile name".into();
            return;
        }
        let id = match self.target(key) {
            Ok(id) => id,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let Some(display) = self.displays.iter().find(|d| d.id == id) else {
            return;
        };
        if !display.supports(&mode) {
            self.status = "This exact mode is no longer supported".into();
            return;
        }
        let label = display.name.clone();
        self.reload_profiles();
        let Some(store) = self.store.as_mut() else {
            self.status = self.store_error.clone().unwrap_or_default();
            return;
        };
        let profile_id = self.editing_profile.clone().unwrap_or_else(|| {
            format!(
                "native-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            )
        });
        let old = store.profiles.iter().position(|p| p.id == profile_id);
        let (created, updated) = old
            .map(|index| {
                let previous = &store.profiles[index];
                (previous.created.clone(), previous.updated.clone())
            })
            .unwrap_or_default();
        let profile = Profile {
            id: profile_id.clone(),
            name: name.trim().into(),
            target: Some(TargetRef {
                id,
                label: label.clone(),
            }),
            monitor_name: Some(label),
            monitor_device: None,
            width: mode.width,
            height: mode.height,
            frequency: mode.refresh_millihz / 1000,
            bpp: mode.bits_per_pixel,
            mode,
            monitor_actions: self.draft_actions.clone(),
            created,
            updated,
        };
        if let Some(index) = old {
            store.profiles[index] = profile;
        } else {
            store.profiles.push(profile);
        }
        match save_profiles(&self.profiles_path, store) {
            Ok(()) => {
                self.status = format!("Profile saved to {}", self.profiles_path.display());
                self.editing_profile = Some(profile_id);
                self.draft_name = name.trim().into();
                self.draft_revision += 1;
                self.reload_profiles();
            }
            Err(e) => {
                self.status = e.to_string();
                self.reload_profiles();
            }
        }
    }
    fn delete_profile(&mut self) {
        let Some(id) = self.editing_profile.clone() else {
            return;
        };
        self.reload_profiles();
        let Some(store) = self.store.as_mut() else {
            self.status = self.store_error.clone().unwrap_or_default();
            return;
        };
        store.profiles.retain(|p| p.id != id);
        match save_profiles(&self.profiles_path, store) {
            Ok(()) => {
                self.editing_profile = None;
                self.draft_name.clear();
                self.draft_actions.clear();
                self.draft_revision += 1;
                self.status = "Profile deleted".into();
            }
            Err(e) => self.status = e.to_string(),
        }
        self.reload_profiles();
    }
    fn apply_saved_profile(&mut self) {
        self.reload_profiles();
        // Preview the persisted entry against a new read-only discovery, never a stale UI list.
        self.refresh();
        let Some(profile) = self.profile().cloned() else {
            self.status = "Select and save a profile first".into();
            return;
        };
        match preview_profile(&profile, &self.displays) {
            Ok(plan) => self.run(move |b| apply_profile(b, &plan)),
            Err(errors) => {
                self.status = format!("Profile preflight failed:\n{}", errors.join("\n"))
            }
        }
    }
    pub fn view(&self) -> View {
        let (pending_id, pending_seconds) = self
            .lifecycle
            .pending()
            .map(|p| (p.id.to_string(), p.remaining(Instant::now()).as_secs() + 1))
            .unwrap_or_default();
        let profile_index = self
            .store
            .as_ref()
            .and_then(|s| {
                s.profiles
                    .iter()
                    .position(|p| Some(&p.id) == self.editing_profile.as_ref())
            })
            .map_or(-1, |i| i as i32);
        let preview = if let Some(error) = &self.store_error {
            format!("Profile file is unreadable; saving is disabled. {error}")
        } else if let Some(profile) = self.profile() {
            let resolved = resolve_target(profile, &self.displays);
            let current_target = match &resolved {
                TargetResolution::Resolved(id) => self.displays.iter().find(|d| &d.id == id),
                _ => None,
            };
            let label = profile
                .target
                .as_ref()
                .map(|target| target.label.as_str())
                .filter(|label| !label.is_empty())
                .or(profile.monitor_name.as_deref())
                .or_else(|| current_target.map(|display| display.name.as_str()))
                .unwrap_or("Unresolved saved target");
            let target_id = profile
                .target
                .as_ref()
                .map(|target| target.id.key())
                .or_else(|| current_target.map(|display| display.id.key()))
                .unwrap_or_else(|| "Unavailable: legacy target is missing or ambiguous".into());
            let mode_label = |mode: &Mode| {
                format!(
                    "{} × {} @ {:.3} Hz · {} bpp",
                    mode.width,
                    mode.height,
                    mode.refresh_hz(),
                    mode.bits_per_pixel
                )
            };
            let current_mode = current_target
                .and_then(|display| display.current_mode.as_ref())
                .map(mode_label)
                .unwrap_or_else(|| "Unavailable (inactive, missing, or ambiguous target)".into());
            let mut lines = vec![
                format!("Saved profile: {}", profile.name),
                format!("Target: {label}\nStable target ID: {target_id}"),
                format!("Mode: {current_mode} → {}", mode_label(&profile.mode)),
            ];
            let actions: Vec<_> = profile
                .monitor_actions
                .iter()
                .filter(|(_, action)| **action != MonitorAction::None)
                .collect();
            if actions.is_empty() {
                lines.push("Saved device actions: no change".into());
            } else {
                lines.push("Saved device actions:".into());
                for (instance, action) in actions {
                    let mut matches = self
                        .devices
                        .iter()
                        .filter(|device| device.instance.eq_ignore_ascii_case(instance));
                    let label = match (matches.next(), matches.next()) {
                        (Some(device), None) => device.name.as_str(),
                        (None, _) => "Missing device",
                        _ => "Ambiguous device identity",
                    };
                    lines.push(format!("{action:?}: {label}\nPnP instance: {instance}"));
                }
            }
            let validation = match preview_profile(profile, &self.displays) {
                Ok(_) => "Ready: current preflight passed.".into(),
                Err(errors) => format!("Cannot apply:\n{}", errors.join("\n")),
            };
            lines.push(validation);
            lines.push("Apply uses this saved entry. Save draft edits before applying.".into());
            lines.join("\n")
        } else {
            format!(
                "New profile draft · exact target and selected mode will be saved.\nFile: {}",
                self.profiles_path.display()
            )
        };
        View {
            demo: self.demo,
            displays: self.displays.clone(),
            devices: self.devices.clone(),
            selected: self.selected.clone(),
            selected_mode: self.selected_mode.clone(),
            status: self.status.clone(),
            pending_id,
            pending_seconds,
            profile_names: self
                .store
                .as_ref()
                .map(|s| s.profiles.iter().map(|p| p.name.clone()).collect())
                .unwrap_or_default(),
            profile_ids: self
                .store
                .as_ref()
                .map(|store| {
                    store
                        .profiles
                        .iter()
                        .map(|profile| profile.id.clone())
                        .collect()
                })
                .unwrap_or_default(),
            profile_index,
            draft_name: self.draft_name.clone(),
            draft_revision: self.draft_revision,
            draft_actions: self.draft_actions.clone(),
            profile_preview: preview,
            profiles_writable: self.store.is_some(),
            device_index: self
                .devices
                .iter()
                .position(|device| Some(&device.instance) == self.selected_device.as_ref())
                .map_or(-1, |index| index as i32),
            selected_device: self.selected_device.clone(),
            device_revision: self.device_revision,
            close_ready: self.close_ready,
            restore_failure: self.last_restore_failure.is_some(),
            mutations_dispatched: self.mutations_dispatched,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_and_refresh_are_read_only_and_preserve_identity() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let id = app.view().displays[1].id.clone();
        app.execute(Command::Select(id.key()));
        app.execute(Command::Refresh);
        assert_eq!(app.view().selected, Some(id));
        assert_eq!(app.view().mutations_dispatched, 0);
        assert!(!temp.path().join("profiles.json").exists());
    }
    #[test]
    fn selected_mode_is_applied_instead_of_a_fixed_index() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let d = app.view().displays[0].clone();
        let mode = d.supported_modes[0].clone();
        app.execute(Command::ApplyMode(d.id.key(), mode.clone()));
        assert_eq!(app.view().displays[0].current_mode, Some(mode));
        assert!(!app.view().pending_id.is_empty());
    }
    #[test]
    fn persisted_create_edit_preview_apply_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut app = App::new(true, path.clone());
        let d = app.view().displays[0].clone();
        app.execute(Command::SaveProfile(
            d.id.key(),
            "Desk".into(),
            d.supported_modes[0].clone(),
        ));
        assert_eq!(load_profiles(&path).unwrap().profiles.len(), 1);
        app.execute(Command::LoadProfile(app.view().profile_ids[0].clone()));
        app.execute(Command::EditAction("B".into(), 2));
        app.execute(Command::EditAction("C".into(), 1));
        app.execute(Command::SaveProfile(
            d.id.key(),
            "Desk edited".into(),
            d.supported_modes[1].clone(),
        ));
        assert_eq!(load_profiles(&path).unwrap().profiles.len(), 1);
        // Unsaved draft changes must not alter the persisted preview or Apply.
        app.execute(Command::EditAction("B".into(), 0));
        let preview = app.view().profile_preview;
        assert!(preview.contains("Saved profile: Desk edited"));
        assert!(preview.contains(&format!("Target: {}", d.name)));
        assert!(preview.contains(&format!("Stable target ID: {}", d.id.key())));
        assert!(preview
            .contains("1920 × 1080 @ 60.000 Hz · 32 bpp → 2560 × 1440 @ 144.000 Hz · 32 bpp"));
        assert!(preview.contains("Disable: Demo monitor B\nPnP instance: B"));
        assert!(preview.contains("Enable: Demo monitor C\nPnP instance: C"));
        assert!(preview.contains("Ready:"));
        assert!(preview.contains("Apply uses this saved entry. Save draft edits before applying."));
        app.execute(Command::ApplyProfile);
        assert!(!app.view().pending_id.is_empty());
        assert_eq!(
            app.view().displays[0].current_mode,
            Some(d.supported_modes[1].clone())
        );
        assert!(!app.view().displays[1].enabled);
    }

    #[test]
    fn saved_preview_shows_unsupported_mode_and_missing_device_preflight_errors() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut app = App::new(true, path.clone());
        let display = app.view().displays[0].clone();
        app.execute(Command::SaveProfile(
            display.id.key(),
            "Unavailable setup".into(),
            display.supported_modes[0].clone(),
        ));
        let mut store = load_profiles(&path).unwrap();
        store.profiles[0].mode = Mode::new(9999, 8888, 240, 32);
        store.profiles[0]
            .monitor_actions
            .insert("DISPLAY\\MISSING\\EXACT".into(), MonitorAction::Enable);
        save_profiles(&path, &store).unwrap();
        app.execute(Command::ShowProfiles);
        let preview = app.view().profile_preview;
        assert!(preview.contains("9999 × 8888 @ 240.000 Hz · 32 bpp"));
        assert!(preview.contains("Enable: Missing device\nPnP instance: DISPLAY\\MISSING\\EXACT"));
        assert!(preview.contains("Cannot apply:"));
        assert!(preview.contains("unsupported"));
        assert!(preview.contains("missing"));
    }
    #[test]
    fn unreadable_profile_file_is_never_overwritten_by_ui() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        std::fs::write(&path, "broken").unwrap();
        let mut app = App::new(true, path.clone());
        let d = app.view().displays[0].clone();
        app.execute(Command::SaveProfile(
            d.id.key(),
            "Desk".into(),
            d.supported_modes[0].clone(),
        ));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
        assert!(!app.view().profiles_writable);
    }

    #[test]
    fn advanced_selection_survives_reordering_and_clears_when_missing() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        app.execute(Command::SelectDevice("B".into()));
        let revision = app.view().device_revision;
        let mut reordered = app.displays.clone();
        reordered.rotate_left(2);
        app.backend = Ok(Backend::Demo(FakeBackend::new(reordered.clone())));
        app.execute(Command::Refresh);
        assert_eq!(app.view().selected_device.as_deref(), Some("B"));
        assert_eq!(app.view().device_index, 2);
        assert!(app.view().device_revision > revision);

        reordered.retain(|display| display.id.pnp.as_ref() != "B");
        app.backend = Ok(Backend::Demo(FakeBackend::new(reordered)));
        app.execute(Command::Refresh);
        assert_eq!(app.view().selected_device, None);
        assert_eq!(app.view().device_index, -1);
        app.execute(Command::SelectDevice("B".into()));
        assert_eq!(app.view().selected_device, None);
        assert_eq!(app.view().mutations_dispatched, 0);
    }

    #[test]
    fn discovery_failure_invalidates_advanced_authorization_revision() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        app.execute(Command::SelectDevice("B".into()));
        let revision = app.view().device_revision;
        app.backend = Err("simulated discovery failure".into());
        app.refresh();
        assert!(app.view().device_revision > revision);
        assert_eq!(app.view().selected_device, None);
        assert_eq!(app.view().device_index, -1);
    }

    #[test]
    fn advanced_selection_rejects_duplicate_case_insensitive_instances() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        app.execute(Command::SelectDevice("A".into()));
        let mut displays = app.displays.clone();
        displays[1].id.pnp = "a".into();
        app.backend = Ok(Backend::Demo(FakeBackend::new(displays)));
        app.refresh();
        assert_eq!(app.view().selected_device, None);
        app.execute(Command::SelectDevice("a".into()));
        assert_eq!(app.view().selected_device, None);
    }

    #[test]
    fn profile_action_edits_replace_and_remove_case_variants() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        app.draft_actions
            .insert("DISPLAY\\ABC\\ONE".into(), MonitorAction::Disable);
        app.execute(Command::EditAction("display\\abc\\one".into(), 1));
        assert_eq!(app.draft_actions.len(), 1);
        assert_eq!(
            app.draft_actions.get("display\\abc\\one"),
            Some(&MonitorAction::Enable)
        );
        app.execute(Command::EditAction("DISPLAY\\ABC\\ONE".into(), 0));
        assert!(app.draft_actions.is_empty());
    }

    #[test]
    fn profile_edit_preserves_existing_timestamp_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut app = App::new(true, path.clone());
        let display = app.view().displays[0].clone();
        app.execute(Command::SaveProfile(
            display.id.key(),
            "Desk".into(),
            display.supported_modes[0].clone(),
        ));
        let mut store = load_profiles(&path).unwrap();
        store.profiles[0].created = Some("2025-01-02T03:04:05Z".into());
        store.profiles[0].updated = Some("2026-02-03T04:05:06Z".into());
        save_profiles(&path, &store).unwrap();
        app.execute(Command::SaveProfile(
            display.id.key(),
            "Desk renamed".into(),
            display.supported_modes[1].clone(),
        ));
        let saved = load_profiles(&path).unwrap();
        assert_eq!(saved.profiles[0].created, store.profiles[0].created);
        assert_eq!(saved.profiles[0].updated, store.profiles[0].updated);
    }

    #[test]
    fn expired_keep_restores_without_persisting() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let display = app.view().displays[0].clone();
        app.lifecycle = OperationController::new(std::time::Duration::ZERO);
        app.execute(Command::ApplyMode(
            display.id.key(),
            display.supported_modes[1].clone(),
        ));
        let id = app.lifecycle.pending().unwrap().id;
        app.execute(Command::Keep(id));
        assert_eq!(app.keep_persist_attempts, 0);
        assert!(app.lifecycle.pending().is_none());
        assert_eq!(app.view().displays[0].current_mode, display.current_mode);
        assert!(app.view().status.contains("restored and verified"));
    }

    #[test]
    fn current_keep_persists_once_and_consumes_pending_identity() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let display = app.view().displays[0].clone();
        app.execute(Command::ApplyMode(
            display.id.key(),
            display.supported_modes[1].clone(),
        ));
        let id = app.lifecycle.pending().unwrap().id;
        app.execute(Command::Keep(id));
        app.execute(Command::Keep(id));
        assert_eq!(app.keep_persist_attempts, 1);
        assert!(app.lifecycle.pending().is_none());
    }

    #[test]
    fn request_close_restores_pending_and_refuses_queued_mutations() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let display = app.view().displays[0].clone();
        app.execute(Command::ApplyMode(
            display.id.key(),
            display.supported_modes[1].clone(),
        ));
        assert!(!app.view().close_ready);
        app.execute(Command::RequestClose);
        assert!(app.view().close_ready);
        assert!(app.lifecycle.pending().is_none());
        assert_eq!(app.view().displays[0].current_mode, display.current_mode);
        let writes = app.view().mutations_dispatched;
        app.execute(Command::Topology(display.id.key(), "disconnect".into()));
        assert_eq!(app.view().mutations_dispatched, writes);
    }

    #[test]
    fn restore_failure_keeps_window_open_even_after_pending_is_consumed() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let display = app.view().displays[0].clone();
        app.execute(Command::ApplyMode(
            display.id.key(),
            display.supported_modes[1].clone(),
        ));
        match &mut app.backend {
            Ok(Backend::Demo(backend)) => backend.set_restore_failure(true),
            _ => panic!("test must use the fake backend"),
        }
        app.execute(Command::RequestClose);
        assert!(!app.view().close_ready);
        assert!(app.lifecycle.pending().is_none());
        assert!(app.view().status.contains("RESTORE FAILED"));
        app.execute(Command::RequestClose);
        assert!(!app.view().close_ready);
        assert!(app.view().status.contains("RESTORE FAILED"));
    }

    #[test]
    fn queued_profile_selection_follows_id_after_reordering_and_refuses_missing_id() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut app = App::new(true, path.clone());
        let display = app.view().displays[0].clone();
        app.execute(Command::SaveProfile(
            display.id.key(),
            "First".into(),
            display.supported_modes[0].clone(),
        ));
        let first = app.view().profile_ids[0].clone();
        app.execute(Command::NewProfile);
        app.execute(Command::SaveProfile(
            display.id.key(),
            "Second".into(),
            display.supported_modes[1].clone(),
        ));
        let mut store = load_profiles(&path).unwrap();
        store.profiles.reverse();
        save_profiles(&path, &store).unwrap();
        app.execute(Command::ShowProfiles);
        app.execute(Command::LoadProfile(first.clone()));
        assert_eq!(app.editing_profile.as_deref(), Some(first.as_str()));
        assert_eq!(app.view().draft_name, "First");
        assert_eq!(app.view().profile_index, 1);
        store.profiles.retain(|profile| profile.id != first);
        save_profiles(&path, &store).unwrap();
        app.execute(Command::ShowProfiles);
        app.execute(Command::LoadProfile(first));
        assert_eq!(app.editing_profile, None);
        assert_eq!(app.view().profile_index, -1);
        assert!(app.view().status.contains("missing or ambiguous"));
        assert_eq!(app.view().mutations_dispatched, 0);
    }

    #[test]
    fn acknowledging_restore_failure_allows_close_without_claiming_restoration() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(true, temp.path().join("profiles.json"));
        let display = app.view().displays[0].clone();
        app.execute(Command::ApplyMode(
            display.id.key(),
            display.supported_modes[1].clone(),
        ));
        match &mut app.backend {
            Ok(Backend::Demo(backend)) => backend.set_restore_failure(true),
            _ => panic!("test must use the fake backend"),
        }
        app.execute(Command::RequestClose);
        assert!(app.view().restore_failure);
        app.execute(Command::AcknowledgeRestoreFailure);
        assert!(!app.view().restore_failure);
        assert!(!app.view().close_ready);
        assert!(app
            .view()
            .status
            .starts_with("Failure acknowledged; restoration was not verified."));
        app.execute(Command::RequestClose);
        assert!(app.view().close_ready);
        assert_eq!(
            app.view().displays[0].current_mode,
            Some(display.supported_modes[1].clone())
        );
    }
}
