use displaymaster::{model::*, native, pnp, profiles};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CYAN: Color32 = Color32::from_rgb(0, 212, 255);
const GREEN: Color32 = Color32::from_rgb(46, 229, 157);
const RED: Color32 = Color32::from_rgb(255, 77, 106);

#[derive(Clone)]
enum Operation {
    Mode(String, Mode),
    Primary(String),
    Disconnect(Vec<String>),
    Extend(Vec<String>),
    Duplicate(String),
    Projection(String),
    Devices(BTreeMap<String, MonitorAction>),
    Profile(Profile),
}
impl Operation {
    fn needs_pnp(&self) -> bool {
        matches!(self, Self::Devices(_))
            || matches!(self, Self::Profile(p) if p.actions().values().any(|a| *a != MonitorAction::None))
    }
    fn apply(self, saved: &[Display]) -> Result<(), String> {
        match self {
            Self::Mode(id, mode) => native::apply_mode(&id, mode),
            Self::Primary(id) => native::primary(&id),
            Self::Disconnect(ids) => native::disconnect(&ids),
            Self::Extend(ids) => native::extend(&ids, saved),
            Self::Duplicate(id) => native::duplicate(&id),
            Self::Projection(preset) => native::projection(&preset),
            Self::Devices(actions) => pnp::actions(&actions),
            Self::Profile(p) => {
                p.validate()?;
                // Enable first so the saved display can acquire an active path.
                let actions = p.actions();
                let enables = actions
                    .iter()
                    .filter(|(_, a)| **a == MonitorAction::Enable)
                    .map(|(id, a)| (id.clone(), *a))
                    .collect::<BTreeMap<_, _>>();
                if !enables.is_empty() {
                    pnp::actions(&enables)?;
                }
                let all = native::displays()?;
                let target = all
                    .iter()
                    .find(|d| d.name == p.monitor_device)
                    .ok_or("Profile display is missing")?;
                if !p.monitor_instance.is_empty()
                    && !target.instance_id.eq_ignore_ascii_case(&p.monitor_instance)
                {
                    return Err("The saved display port now belongs to a different monitor. Edit the profile target.".into());
                }
                if !target.active {
                    native::extend(std::slice::from_ref(&p.monitor_device), saved)?;
                }
                native::apply_mode(&p.monitor_device, p.mode)?;
                let disables = actions
                    .into_iter()
                    .filter(|(_, a)| *a == MonitorAction::Disable)
                    .collect::<BTreeMap<_, _>>();
                if !disables.is_empty() {
                    pnp::actions(&disables)?;
                }
                Ok(())
            }
        }
    }
}
enum Command {
    Refresh,
    Apply(Operation),
    Keep,
    Revert,
    Remove(String),
    Shutdown,
}
#[derive(Default)]
struct State {
    displays: Vec<Display>,
    monitors: Vec<Monitor>,
    monitor_error: Option<String>,
    status: String,
    pending: bool,
    can_keep: bool,
    deadline: Option<Instant>,
}
struct Recovery {
    snapshot: native::Snapshot,
    monitors: Option<Vec<Monitor>>,
    deadline: Option<Instant>,
}
impl Recovery {
    fn restore(&self) -> Result<(), String> {
        if let Some(monitors) = &self.monitors {
            pnp::restore_enabled(monitors)?;
        }
        native::restore(&self.snapshot)?;
        if let Some(monitors) = &self.monitors {
            pnp::restore(monitors)?;
        }
        Ok(())
    }
}
fn worker(rx: mpsc::Receiver<Command>, tx: mpsc::Sender<State>, ctx: egui::Context) {
    let mut pending: Option<Recovery> = None;
    let mut saved: BTreeMap<String, Display> = BTreeMap::new();
    let mut status = "Ready. Select a monitor to begin.".to_owned();
    let mut start_timer = false;
    loop {
        let mut state = State::default();
        match native::displays() {
            Ok(displays) => {
                for d in displays.iter().filter(|d| d.active) {
                    saved.insert(d.name.clone(), d.clone());
                }
                state.displays = displays;
            }
            Err(e) => status = format!("Display discovery failed: {e}"),
        }
        match pnp::monitors() {
            Ok(monitors) => state.monitors = monitors,
            Err(e) => state.monitor_error = Some(e),
        }
        // Start the confirmation interval only after discovery has completed.
        if start_timer {
            if let Some(p) = pending.as_mut() {
                p.deadline = Some(Instant::now() + Duration::from_secs(15));
            }
            start_timer = false;
        }
        state.pending = pending.is_some();
        state.deadline = pending.as_ref().and_then(|p| p.deadline);
        state.can_keep = state.deadline.is_some();
        state.status = status.clone();
        if tx.send(state).is_err() {
            if let Some(p) = pending {
                let _ = p.restore();
            }
            break;
        }
        ctx.request_repaint();
        let command = if let Some(deadline) = pending.as_ref().and_then(|p| p.deadline) {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => Command::Revert,
                Err(_) => Command::Shutdown,
            }
        } else {
            rx.recv().unwrap_or(Command::Shutdown)
        };
        // An expired timeout wins over a queued late Keep or other UI command.
        let command = if !matches!(command, Command::Shutdown)
            && pending
                .as_ref()
                .and_then(|p| p.deadline)
                .is_some_and(|t| Instant::now() >= t)
        {
            Command::Revert
        } else {
            command
        };
        match command {
            Command::Refresh => {
                status = "Display and monitor inventory refreshed".into();
            }
            Command::Apply(operation) => {
                if pending.is_some() {
                    status = "Keep or Revert the pending changes first".into();
                    continue;
                }
                let recovery = native::snapshot().and_then(|snapshot| {
                    Ok(Recovery {
                        snapshot,
                        monitors: if operation.needs_pnp() {
                            Some(pnp::monitors()?)
                        } else {
                            None
                        },
                        deadline: None,
                    })
                });
                match recovery {
                    Err(e) => {
                        status = format!("Could not capture recovery state; no changes sent: {e}")
                    }
                    Ok(recovery) => {
                        let layout: Vec<_> = saved.values().cloned().collect();
                        match operation.apply(&layout) {
                            Ok(()) => {
                                start_timer = true;
                                pending = Some(recovery);
                                status = "Changes applied. Keep within 15 seconds or the previous configuration will be restored.".into();
                            }
                            Err(e) => match recovery.restore() {
                                Ok(()) => {
                                    status = format!(
                                        "Operation failed: {e}\nPrevious configuration restored."
                                    )
                                }
                                Err(restore) => {
                                    status = format!(
                                        "Operation failed: {e}\nRESTORE FAILED: {restore}. Reconnect the display, then retry Revert."
                                    );
                                    pending = Some(recovery);
                                }
                            },
                        }
                    }
                }
            }
            Command::Keep => {
                if pending.as_ref().is_some_and(|p| p.deadline.is_some()) {
                    pending = None;
                    status = "Changes kept".into();
                }
            }
            Command::Revert => {
                if let Some(p) = &pending {
                    match p.restore() {
                        Ok(()) => {
                            pending = None;
                            status = "Previous configuration restored and verified".into();
                        }
                        Err(e) => {
                            status = format!(
                                "RESTORE FAILED: {e}. Reconnect the display and retry Revert."
                            );
                            if let Some(p) = &mut pending {
                                p.deadline = None;
                            }
                        }
                    }
                }
            }
            Command::Remove(id) => {
                if pending.is_some() {
                    status = "Keep or Revert the pending changes before uninstalling".into();
                } else {
                    status = pnp::remove(&id)
                        .map(|_| "Ghost monitor uninstalled".into())
                        .unwrap_or_else(|e| e);
                }
            }
            Command::Shutdown => {
                if let Some(p) = pending {
                    let _ = p.restore();
                }
                break;
            }
        }
    }
}

struct App {
    tx: mpsc::Sender<Command>,
    rx: mpsc::Receiver<State>,
    worker: Option<thread::JoinHandle<()>>,
    state: State,
    busy: bool,
    tab: usize,
    selected: String,
    selected_mode: Option<Mode>,
    search: String,
    profiles_path: PathBuf,
    profiles: Vec<Profile>,
    profile_error: Option<String>,
    draft: Option<Profile>,
    selection: BTreeSet<String>,
    show_phantoms: bool,
    hidden: BTreeSet<String>,
    confirm_remove: Option<String>,
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>, path: PathBuf) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals.panel_fill = Color32::from_rgb(13, 15, 20);
        style.visuals.selection.bg_fill = Color32::from_rgb(24, 75, 95);
        style.visuals.selection.stroke.color = CYAN;
        style.spacing.item_spacing = egui::vec2(10., 9.);
        style.spacing.button_padding = egui::vec2(12., 7.);
        cc.egui_ctx.set_style(style);
        let (tx, worker_rx) = mpsc::channel();
        let (worker_tx, rx) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let worker = thread::spawn(move || worker(worker_rx, worker_tx, ctx));
        let loaded = profiles::load(&path);
        let profile_error = loaded.as_ref().err().cloned();
        Self {
            tx,
            rx,
            worker: Some(worker),
            state: State {
                status: "Reading Windows displays and monitor devices...".into(),
                ..State::default()
            },
            busy: true,
            tab: 0,
            selected: String::new(),
            selected_mode: None,
            search: String::new(),
            profiles_path: path,
            profiles: loaded.unwrap_or_default(),
            profile_error,
            draft: None,
            selection: BTreeSet::new(),
            show_phantoms: false,
            hidden: BTreeSet::new(),
            confirm_remove: None,
        }
    }
    fn send(&mut self, command: Command) {
        if !self.busy {
            if self.tx.send(command).is_ok() {
                self.busy = true;
            } else {
                self.state.status = "Display worker stopped".into();
            }
        }
    }
    fn apply(&mut self, operation: Operation) {
        self.send(Command::Apply(operation));
    }
    fn display_picker(&mut self, ui: &mut egui::Ui) {
        let old = self.selected.clone();
        let label = self
            .state
            .displays
            .iter()
            .find(|d| d.name == self.selected)
            .map(Display::label)
            .unwrap_or_else(|| "Select monitor".into());
        egui::ComboBox::from_id_salt("display")
            .width(440.)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for d in &self.state.displays {
                    ui.selectable_value(&mut self.selected, d.name.clone(), d.label());
                }
            });
        if old != self.selected {
            self.selected_mode = None;
        }
    }
    fn resolution(&mut self, ui: &mut egui::Ui) {
        ui.heading("Resolution");
        self.display_picker(ui);
        if let Some(d) = self.state.displays.iter().find(|d| d.name == self.selected) {
            ui.colored_label(
                CYAN,
                format!(
                    "Current: {}",
                    d.mode
                        .map(|m| m.label())
                        .unwrap_or_else(|| "Disconnected".into())
                ),
            );
            ui.horizontal(|ui| {
                ui.label("Search");
                ui.text_edit_singleline(&mut self.search);
            });
            let query = self.search.to_lowercase().replace('×', "x");
            let mut apply = None;
            ui.add_enabled_ui(!self.busy && !self.state.pending && d.active, |ui| {
                if ui
                    .add_enabled(
                        self.selected_mode.is_some(),
                        egui::Button::new("Apply resolution"),
                    )
                    .clicked()
                {
                    apply = self.selected_mode;
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("modes")
                .show(ui, |ui| {
                    for m in &d.modes {
                        if query.is_empty() || m.label().to_lowercase().contains(&query) {
                            ui.selectable_value(&mut self.selected_mode, Some(*m), m.label());
                        }
                    }
                });
            if let Some(m) = apply {
                self.apply(Operation::Mode(self.selected.clone(), m));
            }
        } else {
            ui.label("Refresh to discover connected displays.");
        }
    }
    fn persist_profiles(&mut self, changed: Vec<Profile>) {
        match profiles::save(&self.profiles_path, &changed) {
            Ok(()) => {
                self.profiles = changed;
                self.profile_error = None;
                self.state.status = "Profiles saved".into();
            }
            Err(e) => {
                self.profile_error = Some(e.clone());
                self.state.status = e;
            }
        }
    }
    fn profiles(&mut self, ui: &mut egui::Ui) {
        ui.heading("Profiles");
        ui.small(self.profiles_path.display().to_string());
        if let Some(e) = &self.profile_error {
            ui.colored_label(RED, e);
        }
        ui.horizontal(|ui| {
            if ui.button("New profile").clicked() {
                let d = self
                    .state
                    .displays
                    .iter()
                    .find(|d| d.name == self.selected)
                    .or_else(|| self.state.displays.iter().find(|d| d.active));
                if let Some(d) = d {
                    self.draft = Some(Profile {
                        id: format!(
                            "p_{}",
                            SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_nanos()
                        ),
                        name: "New profile".into(),
                        monitor_name: d.monitor_name.clone(),
                        monitor_device: d.name.clone(),
                        monitor_instance: d.instance_id.clone(),
                        mode: d.mode.unwrap_or_default(),
                        ..Profile::default()
                    });
                }
            }
            if ui.button("Reload profiles").clicked() {
                match profiles::load(&self.profiles_path) {
                    Ok(p) => {
                        self.profiles = p;
                        self.profile_error = None;
                    }
                    Err(e) => self.profile_error = Some(e),
                }
            }
        });
        let mut apply = None;
        let mut delete = None;
        egui::ScrollArea::vertical()
            .id_salt("profiles")
            .max_height(210.)
            .show(ui, |ui| {
                for p in &self.profiles {
                    ui.group(|ui| {
                        ui.strong(&p.name);
                        ui.colored_label(CYAN, p.mode.label());
                        ui.label(format!("{} - {}", p.monitor_name, p.monitor_device));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.busy && !self.state.pending,
                                    egui::Button::new("Apply"),
                                )
                                .clicked()
                            {
                                apply = Some(p.clone());
                            }
                            if ui.button("Edit").clicked() {
                                let mut p = p.clone();
                                p.monitor_actions = p.actions();
                                self.draft = Some(p);
                            }
                            if ui.button("Delete").clicked() {
                                delete = Some(p.id.clone());
                            }
                        });
                    });
                }
            });
        if let Some(p) = apply {
            self.apply(Operation::Profile(p));
        }
        if let Some(id) = delete {
            self.persist_profiles(
                self.profiles
                    .iter()
                    .filter(|p| p.id != id)
                    .cloned()
                    .collect(),
            );
        }
        let mut save = false;
        let mut cancel = false;
        if let Some(p) = &mut self.draft {
            ui.separator();
            ui.strong("Profile editor");
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut p.name);
            });
            egui::ComboBox::from_id_salt("profile_target")
                .selected_text(&p.monitor_device)
                .show_ui(ui, |ui| {
                    for d in &self.state.displays {
                        if ui
                            .selectable_label(p.monitor_device == d.name, d.label())
                            .clicked()
                        {
                            p.monitor_device = d.name.clone();
                            p.monitor_name = d.monitor_name.clone();
                            p.monitor_instance = d.instance_id.clone();
                        }
                    }
                });
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add(egui::DragValue::new(&mut p.mode.width).range(1..=65535));
                ui.label("Height");
                ui.add(egui::DragValue::new(&mut p.mode.height).range(1..=65535));
                ui.label("Hz");
                ui.add(egui::DragValue::new(&mut p.mode.frequency).range(1..=2000));
                egui::ComboBox::from_id_salt("bpp")
                    .selected_text(format!("{} bpp", p.mode.bpp))
                    .show_ui(ui, |ui| {
                        for bpp in [8, 16, 24, 32] {
                            ui.selectable_value(&mut p.mode.bpp, bpp, format!("{bpp} bpp"));
                        }
                    });
            });
            ui.small("Custom modes must first be added using your GPU control panel or CRU.");
            egui::ScrollArea::vertical()
                .id_salt("profile_actions")
                .max_height(160.)
                .show(ui, |ui| {
                    for m in &self.state.monitors {
                        ui.horizontal(|ui| {
                            ui.label(&m.name).on_hover_text(&m.instance_id);
                            let action =
                                p.monitor_actions.entry(m.instance_id.clone()).or_default();
                            egui::ComboBox::from_id_salt(("action", &m.instance_id))
                                .selected_text(action.label())
                                .show_ui(ui, |ui| {
                                    for a in [
                                        MonitorAction::None,
                                        MonitorAction::Enable,
                                        MonitorAction::Disable,
                                    ] {
                                        ui.selectable_value(action, a, a.label());
                                    }
                                });
                        });
                    }
                });
            ui.horizontal(|ui| {
                save = ui.button("Save profile").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        }
        if save {
            let mut p = self.draft.as_ref().unwrap().clone();
            p.disable_monitors = p
                .monitor_actions
                .iter()
                .filter(|(_, a)| **a == MonitorAction::Disable)
                .map(|(id, _)| id.clone())
                .collect();
            let mut changed = self.profiles.clone();
            if let Some(old) = changed.iter_mut().find(|old| old.id == p.id) {
                *old = p;
            } else {
                changed.push(p);
            }
            self.persist_profiles(changed);
            if self.profile_error.is_none() {
                self.draft = None;
            }
        }
        if cancel {
            self.draft = None;
        }
    }
    fn monitors(&mut self, ui: &mut egui::Ui) {
        ui.heading("Monitors");
        ui.label("TrueStretch: disable secondary monitors so games use the primary display.");
        if let Some(e) = &self.state.monitor_error {
            ui.colored_label(RED, e);
        }
        let mut operation = None;
        ui.add_enabled_ui(
            !self.busy && !self.state.pending && self.state.monitor_error.is_none(),
            |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Enable all").clicked() {
                        operation = Some(
                            self.state
                                .monitors
                                .iter()
                                .filter(|m| m.present && !m.enabled)
                                .map(|m| (m.instance_id.clone(), MonitorAction::Enable))
                                .collect(),
                        );
                    }
                    if ui.button("Disable secondary monitors").clicked() {
                        let primary = self
                            .state
                            .displays
                            .iter()
                            .find(|d| d.primary)
                            .map(|d| d.instance_id.as_str());
                        operation = Some(
                            self.state
                                .monitors
                                .iter()
                                .filter(|m| {
                                    m.present
                                        && m.enabled
                                        && primary.is_some_and(|p| {
                                            !p.eq_ignore_ascii_case(&m.instance_id)
                                        })
                                })
                                .map(|m| (m.instance_id.clone(), MonitorAction::Disable))
                                .collect(),
                        );
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("monitors")
                    .show(ui, |ui| {
                        for m in &self.state.monitors {
                            ui.group(|ui| {
                                ui.strong(&m.name);
                                ui.small(&m.instance_id);
                                ui.horizontal(|ui| {
                                    ui.colored_label(
                                        if m.enabled && m.present { GREEN } else { RED },
                                        format!(
                                            "{} | {} | problem {}",
                                            if !m.present {
                                                "Ghost / absent"
                                            } else if m.enabled {
                                                "Enabled"
                                            } else {
                                                "Disabled"
                                            },
                                            m.status,
                                            m.problem
                                        ),
                                    );
                                    if m.present
                                        && ui
                                            .button(if m.enabled { "Disable" } else { "Enable" })
                                            .clicked()
                                    {
                                        operation = Some(BTreeMap::from([(
                                            m.instance_id.clone(),
                                            if m.enabled {
                                                MonitorAction::Disable
                                            } else {
                                                MonitorAction::Enable
                                            },
                                        )]));
                                    }
                                    if !m.present && ui.button("Uninstall ghost").clicked() {
                                        self.confirm_remove = Some(m.instance_id.clone());
                                    }
                                });
                            });
                        }
                    });
            },
        );
        if let Some(actions) = operation {
            self.apply(Operation::Devices(actions));
        }
    }
    fn topology(&mut self, ui: &mut egui::Ui) {
        ui.heading("Topology & displays");
        let mut operation = None;
        ui.add_enabled_ui(!self.busy && !self.state.pending, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (title, preset) in [
                    ("PC screen only", "internal"),
                    ("Duplicate", "clone"),
                    ("Extend", "extend"),
                    ("Second screen only", "external"),
                ] {
                    if ui.button(title).clicked() {
                        operation = Some(Operation::Projection(preset.into()));
                    }
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let selected: Vec<_> = self.selection.iter().cloned().collect();
                if ui
                    .add_enabled(
                        !selected.is_empty(),
                        egui::Button::new("Disconnect selected"),
                    )
                    .clicked()
                {
                    operation = Some(Operation::Disconnect(selected.clone()));
                }
                if ui
                    .add_enabled(!selected.is_empty(), egui::Button::new("Extend selected"))
                    .clicked()
                {
                    operation = Some(Operation::Extend(selected));
                }
                ui.checkbox(&mut self.show_phantoms, "Show phantom displays");
                if ui.button("Show hidden").clicked() {
                    self.hidden.clear();
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("topology")
                .show(ui, |ui| {
                    for d in &self.state.displays {
                        if self.hidden.contains(&d.name) || (d.phantom() && !self.show_phantoms) {
                            continue;
                        }
                        ui.group(|ui| {
                            let mut selected = self.selection.contains(&d.name);
                            if ui
                                .add_enabled(
                                    !d.primary,
                                    egui::Checkbox::new(&mut selected, d.label()),
                                )
                                .changed()
                            {
                                if selected {
                                    self.selection.insert(d.name.clone());
                                } else {
                                    self.selection.remove(&d.name);
                                }
                            }
                            if let Some(m) = d.mode {
                                ui.small(format!("{} | position ({}, {})", m.label(), d.x, d.y));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if d.active && !d.primary {
                                    if ui.button("Disconnect").clicked() {
                                        operation =
                                            Some(Operation::Disconnect(vec![d.name.clone()]));
                                    }
                                    if ui.button("Duplicate primary").clicked() {
                                        operation = Some(Operation::Duplicate(d.name.clone()));
                                    }
                                    if ui.button("Make main").clicked() {
                                        operation = Some(Operation::Primary(d.name.clone()));
                                    }
                                } else if !d.active {
                                    if ui.button("Extend").clicked() {
                                        operation = Some(Operation::Extend(vec![d.name.clone()]));
                                    }
                                    if ui.button("Hide").clicked() {
                                        self.hidden.insert(d.name.clone());
                                    }
                                }
                            });
                        });
                    }
                });
        });
        if let Some(op) = operation {
            self.apply(op);
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(state) = self.rx.try_recv() {
            self.state = state;
            self.busy = false;
            if !self.state.displays.iter().any(|d| d.name == self.selected) {
                self.selected = self
                    .state
                    .displays
                    .iter()
                    .find(|d| d.primary)
                    .map(|d| d.name.clone())
                    .unwrap_or_default();
                self.selected_mode = None;
            }
            self.selection
                .retain(|name| self.state.displays.iter().any(|d| d.name == *name));
        }
        if ctx.input(|i| i.viewport().close_requested()) && (self.busy || self.state.pending) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.state.status =
                "Wait for the operation, then Keep or Revert before closing.".into();
        }
        egui::TopBottomPanel::bottom("status")
            .resizable(true)
            .default_height(110.)
            .show(ctx, |ui| {
                if self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Working...");
                    });
                }
                if self.state.pending {
                    ui.horizontal(|ui| {
                        let remaining = self
                            .state
                            .deadline
                            .map(|t| t.saturating_duration_since(Instant::now()).as_secs());
                        ui.colored_label(
                            CYAN,
                            remaining
                                .map(|n| format!("Reverting in {n}s"))
                                .unwrap_or_else(|| "Recovery required".into()),
                        );
                        if ui
                            .add_enabled(
                                !self.busy && self.state.can_keep,
                                egui::Button::new("Keep changes"),
                            )
                            .clicked()
                        {
                            self.send(Command::Keep);
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("Revert"))
                            .clicked()
                        {
                            self.send(Command::Revert);
                        }
                    });
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(&self.state.status);
                });
            });
        egui::SidePanel::left("sidebar")
            .exact_width(175.)
            .show(ctx, |ui| {
                ui.add_space(20.);
                ui.heading(RichText::new("DISPLAY\nMASTER").color(CYAN));
                ui.small("v2.0 - Rust");
                ui.add_space(25.);
                for (i, title) in ["Resolution", "Profiles", "Monitors", "Topology"]
                    .iter()
                    .enumerate()
                {
                    ui.selectable_value(&mut self.tab, i, *title);
                }
                ui.add_space(24.);
                if ui
                    .add_enabled(
                        !self.busy && !self.state.pending,
                        egui::Button::new("Refresh"),
                    )
                    .clicked()
                {
                    self.send(Command::Refresh);
                }
                ui.separator();
                ui.colored_label(
                    if native::admin() {
                        GREEN
                    } else {
                        Color32::GOLD
                    },
                    if native::admin() {
                        "Administrator"
                    } else {
                        "Standard user"
                    },
                );
                if !native::admin()
                    && ui
                        .add_enabled(
                            !self.state.pending && !self.busy,
                            egui::Button::new("Run as Admin"),
                        )
                        .clicked()
                {
                    match native::elevate(&self.profiles_path) {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.state.status = e,
                    }
                }
            });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            0 => self.resolution(ui),
            1 => {
                egui::ScrollArea::vertical()
                    .id_salt("profile_page")
                    .show(ui, |ui| self.profiles(ui));
            }
            2 => self.monitors(ui),
            _ => self.topology(ui),
        });
        if let Some(id) = self.confirm_remove.clone() {
            egui::Window::new("Uninstall ghost monitor?")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("This removes the selected absent device from Device Manager.");
                    ui.monospace(&id);
                    ui.horizontal(|ui| {
                        if ui.button("Uninstall").clicked() {
                            self.confirm_remove = None;
                            self.send(Command::Remove(id));
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_remove = None;
                        }
                    });
                });
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let value = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    let path = value("--profiles").unwrap_or_else(profiles::default_path);
    if let Some(report) = value("--discovery-smoke") {
        let displays = native::displays()?;
        let monitors = pnp::monitors();
        let report_data = serde_json::json!({"displays":displays,"monitors":monitors.as_ref().ok(),"monitor_error":monitors.as_ref().err(),"mutations_dispatched":0});
        std::fs::write(report, serde_json::to_vec_pretty(&report_data)?)?;
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000., 740.])
            .with_min_inner_size([820., 600.]),
        ..Default::default()
    };
    eframe::run_native(
        "DisplayMaster - Resolution & Monitor Manager",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, path)))),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
