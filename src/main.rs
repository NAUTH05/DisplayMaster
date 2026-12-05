#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
use app::{App, Command, View};
use displaymaster::{Mode, MonitorAction};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

slint::include_modules!();

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}
fn strings(items: Vec<String>) -> ModelRc<SharedString> {
    model(items.into_iter().map(Into::into).collect())
}

fn render(window: &MainWindow, view: View) {
    if view.close_ready {
        let _ = slint::quit_event_loop();
        return;
    }
    let selected = view
        .displays
        .iter()
        .find(|d| Some(&d.id) == view.selected.as_ref());
    let min_x = view
        .displays
        .iter()
        .map(|d| d.position.0)
        .min()
        .unwrap_or(0);
    let min_y = view
        .displays
        .iter()
        .map(|d| d.position.1)
        .min()
        .unwrap_or(0);
    let max_x = view
        .displays
        .iter()
        .map(|d| d.position.0 + d.current_mode.as_ref().map_or(640, |m| m.width as i32))
        .max()
        .unwrap_or(640);
    let max_y = view
        .displays
        .iter()
        .map(|d| d.position.1 + d.current_mode.as_ref().map_or(360, |m| m.height as i32))
        .max()
        .unwrap_or(360);
    let scale = (520.0 / (max_x - min_x).max(1) as f32).min(225.0 / (max_y - min_y).max(1) as f32);
    let items = view
        .displays
        .iter()
        .enumerate()
        .map(|(index, d)| DisplayItem {
            id_key: d.id.key().into(),
            label: format!("{} · {}", index + 1, d.name).into(),
            details: format!(
                "{:?} · {}",
                d.connection,
                d.current_mode
                    .as_ref()
                    .map(|m| format!("{}×{} @ {:.3} Hz", m.width, m.height, m.refresh_hz()))
                    .unwrap_or_else(|| "No active mode".into())
            )
            .into(),
            primary: d.primary,
            active: d.usable(),
            selected: Some(&d.id) == view.selected.as_ref(),
            map_x: (d.position.0 - min_x) as f32 * scale,
            map_y: (d.position.1 - min_y) as f32 * scale,
            map_width: (d.current_mode.as_ref().map_or(640, |m| m.width) as f32 * scale).max(55.0),
            map_height: (d.current_mode.as_ref().map_or(360, |m| m.height) as f32 * scale)
                .max(40.0),
        })
        .collect();
    window.set_displays(model(items));
    window.set_demo(view.demo);
    window.set_selected_key(selected.map(|d| d.id.key()).unwrap_or_default().into());
    window.set_selected_name(
        selected
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "No display selected".into())
            .into(),
    );
    window.set_selected_details(
        selected
            .map(|d| {
                format!(
                    "{} · {:?} · position ({}, {})\nAdapter: {} · target: {}\nPnP: {}",
                    if d.primary { "Primary" } else { "Secondary" },
                    d.connection,
                    d.position.0,
                    d.position.1,
                    d.id.adapter,
                    d.id.physical,
                    d.id.pnp
                )
            })
            .unwrap_or_else(|| "Refresh and select a current target to make changes.".into())
            .into(),
    );
    window.set_selected_available(selected.is_some());
    let modes = selected
        .map(|d| d.supported_modes.clone())
        .unwrap_or_default();
    let mode_token = format!(
        "{}:{:?}",
        selected.map(|d| d.id.key()).unwrap_or_default(),
        view.selected_mode
    );
    let old_token = window.get_mode_token();
    let old_mode = selected_mode(window);
    window.set_mode_labels(strings(
        modes
            .iter()
            .map(|m| {
                format!(
                    "{} × {} · {:.3} Hz · {} bpp",
                    m.width,
                    m.height,
                    m.refresh_hz(),
                    m.bits_per_pixel
                )
            })
            .collect(),
    ));
    window.set_modes(model(
        modes
            .iter()
            .map(|m| ModeItem {
                width: m.width as i32,
                height: m.height as i32,
                refresh_millihz: m.refresh_millihz as i32,
                bpp: m.bits_per_pixel as i32,
            })
            .collect(),
    ));
    let retained_mode = if old_token.as_str() == mode_token {
        old_mode.as_ref()
    } else {
        view.selected_mode.as_ref()
    };
    let mode_index = modes
        .iter()
        .position(|m| Some(m) == retained_mode)
        .map_or(-1, |i| i as i32);
    window.set_mode_index(mode_index);
    window.set_current_mode_index(
        modes
            .iter()
            .position(|m| selected.and_then(|d| d.current_mode.as_ref()) == Some(m))
            .map_or(-1, |i| i as i32),
    );
    window.set_mode_token(mode_token.into());
    let partners: Vec<_> = view
        .displays
        .iter()
        .filter(|d| Some(&d.id) != view.selected.as_ref())
        .collect();
    let partner_key = usize::try_from(window.get_partner_index())
        .ok()
        .and_then(|i| window.get_partner_keys().row_data(i));
    window.set_partner_labels(strings(
        partners
            .iter()
            .map(|d| format!("{} · {}", d.name, d.id.physical))
            .collect(),
    ));
    window.set_partner_keys(strings(partners.iter().map(|d| d.id.key()).collect()));
    window.set_partner_index(
        partner_key
            .and_then(|key| partners.iter().position(|d| d.id.key() == key.as_str()))
            .map_or(-1, |i| i as i32),
    );
    window.set_pending_active(!view.pending_id.is_empty());
    window.set_pending_id(view.pending_id.clone().into());
    window.set_pending(if view.pending_id.is_empty() {
        "No unconfirmed change".into()
    } else {
        format!(
            "Operation {} · {} seconds remaining · Keep or automatically revert",
            view.pending_id, view.pending_seconds
        )
        .into()
    });
    window.set_status(view.status.into());
    window.set_restore_failure(view.restore_failure);
    window.set_profile_names(strings(
        std::iter::once("New draft (select a saved profile to edit)".into())
            .chain(view.profile_names)
            .collect(),
    ));
    window.set_profile_ids(strings(view.profile_ids));
    window.set_profile_index(view.profile_index + 1);
    let draft_token = view.draft_revision.to_string();
    if window.get_draft_token().as_str() != draft_token {
        window.set_profile_name(view.draft_name.into());
        window.set_draft_token(draft_token.into());
    }
    let mut actions: Vec<ActionItem> = view
        .devices
        .iter()
        .map(|d| ActionItem {
            instance_id: d.instance.clone().into(),
            label: d.name.clone().into(),
            action: match view
                .draft_actions
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(&d.instance))
                .map(|(_, action)| *action)
                .unwrap_or_default()
            {
                MonitorAction::None => 0,
                MonitorAction::Enable => 1,
                MonitorAction::Disable => 2,
            },
        })
        .collect();
    for (instance, action) in &view.draft_actions {
        if !view
            .devices
            .iter()
            .any(|d| d.instance.eq_ignore_ascii_case(instance))
        {
            actions.push(ActionItem {
                instance_id: instance.clone().into(),
                label: "Missing saved device".into(),
                action: match action {
                    MonitorAction::None => 0,
                    MonitorAction::Enable => 1,
                    MonitorAction::Disable => 2,
                },
            });
        }
    }
    window.set_profile_actions(model(actions));
    window.set_profile_preview(view.profile_preview.into());
    window.set_profiles_writable(view.profiles_writable);
    let advanced_token = format!("{}:{:?}", view.device_revision, view.selected_device);
    if window.get_advanced_token().as_str() != advanced_token {
        window.set_advanced_confirm(false);
        window.set_advanced_token(advanced_token.into());
    }
    window.set_devices(model(
        view.devices
            .iter()
            .map(|d| DeviceItem {
                instance_id: d.instance.clone().into(),
                label: d.name.clone().into(),
                present: d.present,
                enabled: d.enabled,
            })
            .collect(),
    ));
    window.set_device_index(view.device_index);
    let device = view.devices.get(view.device_index as usize);
    window.set_device_present(device.is_some_and(|d| d.present));
    window.set_device_details(
        device
            .map(|d| format!("{}\nExact instance: {}\n{}", d.name, d.instance, d.details))
            .unwrap_or_else(|| "Select a device to inspect its exact instance identity.".into())
            .into(),
    );
    window.set_busy(false);
}

fn selected_mode(window: &MainWindow) -> Option<Mode> {
    let index = window.get_mode_index();
    if index < 0 {
        return None;
    }
    window.get_modes().row_data(index as usize).map(|m| Mode {
        width: m.width as u32,
        height: m.height as u32,
        refresh_millihz: m.refresh_millihz as u32,
        bits_per_pixel: m.bpp as u16,
    })
}
fn send(window: &MainWindow, tx: &mpsc::Sender<Command>, command: Command) {
    window.set_busy(true);
    if tx.send(command).is_err() {
        window.set_busy(false);
        window.set_status("Background worker stopped; restart DisplayMaster.".into());
    }
}
fn report(path: &Option<PathBuf>, view: &View) -> Result<(), String> {
    if let Some(path) = path {
        let bytes = serde_json::to_vec_pretty(view).map_err(|e| e.to_string())?;
        std::fs::write(path, bytes)
            .map_err(|e| format!("Could not write discovery report {}: {e}", path.display()))?;
    }
    Ok(())
}

fn default_profiles_path(
    working_dir: &Path,
    executable_dir: Option<&Path>,
    local_data: Option<&Path>,
) -> PathBuf {
    // Preserve portable/legacy stores, including unreadable stores whose errors
    // must remain visible rather than silently opening a different empty file.
    for directory in std::iter::once(working_dir).chain(executable_dir) {
        let path = directory.join("display_profiles.json");
        if path.try_exists().unwrap_or(true) {
            return path;
        }
    }
    local_data
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.join("DisplayMaster").join("display_profiles.json"))
        .unwrap_or_else(|| working_dir.join("display_profiles.json"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(windows, feature = "windows-integration"))]
    if let Some(code) = displaymaster::windows_backend::run_device_helper_from_args() {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo");
    let smoke_ui = args.iter().any(|a| a == "--smoke-ui");
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    let working_dir = std::env::current_dir()?;
    let executable = std::env::current_exe().ok();
    let local_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let profiles = value("--profiles").unwrap_or_else(|| {
        default_profiles_path(
            &working_dir,
            executable.as_deref().and_then(Path::parent),
            local_data.as_deref(),
        )
    });
    let smoke = value("--discovery-smoke");
    if smoke.is_some() && !smoke_ui {
        let mut app = App::new(demo, profiles);
        app.execute(Command::Refresh);
        report(&smoke, &app.view()).map_err(std::io::Error::other)?;
        return if app.view().displays.is_empty() {
            Err("Read-only discovery found no display targets; see smoke report".into())
        } else {
            Ok(())
        };
    }
    let window = MainWindow::new()?;
    window.set_status("Discovering Windows display paths and monitor devices…".into());
    let (tx, rx) = mpsc::channel::<Command>();
    let weak = window.as_weak();
    let worker = std::thread::spawn(move || {
        let mut app = App::new(demo, profiles);
        let publish = |mut view: View| {
            if let Err(error) = report(&smoke, &view) {
                view.status.push_str(&format!("\n{error}"));
            }
            let _ = weak.upgrade_in_event_loop(move |window| render(&window, view));
        };
        publish(app.view());
        loop {
            let timeout = app.lifecycle.pending().map(|p| {
                p.remaining(std::time::Instant::now())
                    .min(Duration::from_secs(1))
            });
            let command = match timeout {
                Some(timeout) => rx.recv_timeout(timeout),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match command {
                Ok(command) => {
                    // Expiration wins over queued UI commands, including a late Keep.
                    app.tick();
                    if !app.execute(command) {
                        let _ = report(&smoke, &app.view());
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => app.tick(),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    app.execute(Command::Shutdown);
                    let _ = report(&smoke, &app.view());
                    break;
                }
            }
            publish(app.view());
        }
    });
    macro_rules! callback {
        ($method:ident, |$ui:ident, $tx:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
            let weak=window.as_weak();let sender=tx.clone();
            window.$method(move|$($arg:$ty),*|{if let Some($ui)=weak.upgrade(){let $tx=&sender;$body}});
        }};
    }
    callback!(on_select_display, |ui, tx, key: SharedString| {
        send(&ui, tx, Command::Select(key.to_string()));
    });
    callback!(on_refresh_displays, |ui, tx| {
        send(&ui, tx, Command::Refresh);
    });
    callback!(on_apply_mode, |ui, tx| {
        if let Some(mode) = selected_mode(&ui) {
            send(
                &ui,
                tx,
                Command::ApplyMode(ui.get_selected_key().to_string(), mode),
            );
        }
    });
    callback!(on_topology, |ui, tx, action: SharedString| {
        send(
            &ui,
            tx,
            Command::Topology(ui.get_selected_key().to_string(), action.to_string()),
        );
    });
    callback!(on_clone_pair, |ui, tx| {
        let index = ui.get_partner_index();
        if index >= 0 {
            if let Some(key) = ui.get_partner_keys().row_data(index as usize) {
                send(
                    &ui,
                    tx,
                    Command::Clone(ui.get_selected_key().to_string(), key.to_string()),
                );
            }
        }
    });
    callback!(on_keep_changes, |ui, tx, id: SharedString| {
        if let Ok(id) = id.parse() {
            send(&ui, tx, Command::Keep(id));
        }
    });
    callback!(on_revert_changes, |ui, tx, id: SharedString| {
        if let Ok(id) = id.parse() {
            send(&ui, tx, Command::Revert(id));
        }
    });
    callback!(on_show_profiles, |ui, tx| {
        send(&ui, tx, Command::ShowProfiles);
    });
    callback!(on_load_profile, |ui, tx, index: i32| {
        if index == 0 {
            send(&ui, tx, Command::NewProfile);
        } else if index > 0 {
            if let Some(id) = ui.get_profile_ids().row_data((index - 1) as usize) {
                send(&ui, tx, Command::LoadProfile(id.to_string()));
            }
        }
    });
    callback!(on_acknowledge_restore_failure, |ui, tx| {
        send(&ui, tx, Command::AcknowledgeRestoreFailure);
    });
    callback!(on_new_profile, |ui, tx| {
        send(&ui, tx, Command::NewProfile);
    });
    callback!(on_save_profile, |ui, tx| {
        if let Some(mode) = selected_mode(&ui) {
            send(
                &ui,
                tx,
                Command::SaveProfile(
                    ui.get_selected_key().to_string(),
                    ui.get_profile_name().to_string(),
                    mode,
                ),
            );
        }
    });
    callback!(on_delete_profile, |ui, tx| {
        send(&ui, tx, Command::DeleteProfile);
    });
    callback!(on_apply_profile, |ui, tx| {
        send(&ui, tx, Command::ApplyProfile);
    });
    callback!(
        on_edit_profile_action,
        |ui, tx, instance: SharedString, index: i32| {
            send(&ui, tx, Command::EditAction(instance.to_string(), index));
        }
    );
    callback!(on_select_device, |ui, tx, index: i32| {
        if index >= 0 {
            if let Some(device) = ui.get_devices().row_data(index as usize) {
                send(
                    &ui,
                    tx,
                    Command::SelectDevice(device.instance_id.to_string()),
                );
            }
        }
    });
    let close_tx = tx.clone();
    window.window().on_close_requested(move || {
        let _ = close_tx.send(Command::RequestClose);
        slint::CloseRequestResponse::KeepWindowShown
    });
    callback!(on_device_action, |ui, tx, action: SharedString| {
        let index = ui.get_device_index();
        if index >= 0 && ui.get_advanced_confirm() {
            if let Some(device) = ui.get_devices().row_data(index as usize) {
                ui.set_advanced_confirm(false);
                send(
                    &ui,
                    tx,
                    Command::DeviceAction(device.instance_id.to_string(), action.to_string()),
                );
            }
        }
    });
    if smoke_ui {
        let sender = tx.clone();
        slint::Timer::single_shot(Duration::from_secs(2), move || {
            let _ = sender.send(Command::Refresh);
        });
        slint::Timer::single_shot(Duration::from_secs(6), || {
            let _ = slint::quit_event_loop();
        });
    }
    let result = window.run();
    let _ = tx.send(Command::Shutdown);
    drop(tx);
    if worker.join().is_err() {
        return Err("Display worker panicked".into());
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod profile_path_tests {
    use super::default_profiles_path;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn shortcut_start_uses_user_data_without_creating_any_files() {
        let directory = tempdir().unwrap();
        let working = directory.path().join("protected-launcher");
        let executable = directory.path().join("application");
        let local_data = directory.path().join("user-data");
        assert_eq!(
            default_profiles_path(&working, Some(&executable), Some(&local_data)),
            local_data
                .join("DisplayMaster")
                .join("display_profiles.json")
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn existing_working_directory_profile_is_preserved_even_when_malformed() {
        let directory = tempdir().unwrap();
        let legacy = directory.path().join("display_profiles.json");
        fs::write(&legacy, b"malformed recovery data").unwrap();
        assert_eq!(
            default_profiles_path(directory.path(), None, Some(&directory.path().join("user"))),
            legacy
        );
        assert_eq!(fs::read(legacy).unwrap(), b"malformed recovery data");
    }

    #[test]
    fn existing_executable_adjacent_portable_profile_is_reused() {
        let directory = tempdir().unwrap();
        let legacy = directory.path().join("display_profiles.json");
        fs::write(&legacy, b"[]").unwrap();
        assert_eq!(
            default_profiles_path(
                &directory.path().join("unrelated-launcher"),
                Some(directory.path()),
                Some(&directory.path().join("user"))
            ),
            legacy
        );
    }
}
