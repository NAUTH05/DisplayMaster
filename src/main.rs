#![cfg_attr(windows, windows_subsystem = "windows")]

//! Native Slint front end.  The display state and operations live in the
//! library crate so the same state machine can be exercised by fake-backend
//! tests without touching a real monitor.

use displaymaster::{
    AdapterId, ConnectionState, DisplayBackend, DisplayId, DisplayPathId, DisplayState,
    FakeBackend, Mode, PhysicalTargetId, PnpInstanceId, Snapshot,
};
use slint::{ModelRc, SharedString, VecModel, Weak};
use std::{cell::RefCell, rc::Rc, time::Duration};

slint::include_modules!();

#[cfg(all(windows, feature = "windows-integration"))]
mod windows_backend;

fn display_id(name: &str) -> DisplayId {
    DisplayId {
        adapter: AdapterId::from("adapter0"),
        path: DisplayPathId::from(name),
        physical: PhysicalTargetId::from(name),
        pnp: PnpInstanceId::from(name),
    }
}

fn sample_backend() -> FakeBackend {
    let mode = Mode::new(1920, 1080, 60, 32);
    let high = Mode::new(2560, 1440, 144, 32);
    let make = |name: &str, x: i32, primary: bool| DisplayState {
        id: display_id(name),
        name: format!("Monitor {name}"),
        primary,
        connection: ConnectionState::Active,
        current_mode: Some(mode.clone()),
        supported_modes: vec![mode.clone(), high.clone()],
        position: (x, 0),
        enabled: true,
        clone_group: None,
    };
    FakeBackend::new(vec![
        make("A", 0, true),
        make("B", 1920, false),
        make("C", 3840, false),
    ])
}

fn set_view(
    window: &MainWindow,
    backend: &FakeBackend,
    selected: usize,
    status: &str,
    pending: &str,
) {
    let displays = backend.enumerate();
    let min_x = displays.iter().map(|d| d.position.0).min().unwrap_or(0);
    let min_y = displays.iter().map(|d| d.position.1).min().unwrap_or(0);
    let max_x = displays
        .iter()
        .map(|d| d.position.0 + d.current_mode.as_ref().map_or(320, |m| m.width as i32))
        .max()
        .unwrap_or(320);
    let max_y = displays
        .iter()
        .map(|d| d.position.1 + d.current_mode.as_ref().map_or(180, |m| m.height as i32))
        .max()
        .unwrap_or(180);
    let scale = (500.0 / (max_x - min_x).max(1) as f32)
        .min(220.0 / (max_y - min_y).max(1) as f32)
        .max(0.08);
    let items = displays
        .iter()
        .map(|d| DisplayItem {
            label: SharedString::from(d.name.as_str()),
            details: SharedString::from(format!(
                "{} · {}×{} @ {:.0} Hz · ({}, {})",
                if d.primary { "Primary" } else { "Extended" },
                d.current_mode.as_ref().map_or(0, |m| m.width),
                d.current_mode.as_ref().map_or(0, |m| m.height),
                d.current_mode.as_ref().map_or(0.0, Mode::refresh_hz),
                d.position.0,
                d.position.1
            )),
            primary: d.primary,
            map_x: ((d.position.0 - min_x) as f32 * scale).max(0.0),
            map_y: ((d.position.1 - min_y) as f32 * scale).max(0.0),
            map_width: (d.current_mode.as_ref().map_or(320, |m| m.width) as f32 * scale).max(72.0),
            map_height: (d.current_mode.as_ref().map_or(180, |m| m.height) as f32 * scale)
                .max(48.0),
        })
        .collect::<Vec<_>>();
    window.set_displays(ModelRc::new(VecModel::from(items)));
    if let Some(d) = displays.get(selected) {
        window.set_selected_name(SharedString::from(d.name.clone()));
        window.set_selected_details(SharedString::from(format!(
            "Target {} · {:?} · {}",
            d.id.key(),
            d.connection,
            if d.enabled { "enabled" } else { "disabled" }
        )));
    }
    window.set_status(SharedString::from(status));
    window.set_pending(SharedString::from(pending));
    window.set_profile_preview(SharedString::from(
        "Profiles preview target identity, mode, and Enable / Disable actions before apply.",
    ));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let window = MainWindow::new()?;
    let backend = Rc::new(RefCell::new(sample_backend()));
    let selected = Rc::new(RefCell::new(0usize));
    let snapshot: Rc<RefCell<Option<Snapshot>>> = Rc::new(RefCell::new(None));
    #[cfg(all(windows, feature = "windows-integration"))]
    let native_status = match windows_backend::query_active_paths() {
        Ok((paths, _)) => format!(
            "Windows display paths discovered: {} · no changes pending",
            paths.len()
        ),
        Err(error) => format!("Windows display query failed: {error} · fake backend available"),
    };
    #[cfg(not(all(windows, feature = "windows-integration")))]
    let native_status = "Development mode · fake backend active · no changes pending".to_owned();
    set_view(
        &window,
        &backend.borrow(),
        0,
        &native_status,
        "No pending change",
    );

    {
        let weak = window.as_weak();
        let backend = Rc::clone(&backend);
        let selected = Rc::clone(&selected);
        window.on_select_display(move |index| {
            let index = index.max(0) as usize;
            *selected.borrow_mut() = index;
            if let Some(window) = weak.upgrade() {
                set_view(
                    &window,
                    &backend.borrow(),
                    index,
                    "Selection updated",
                    "No pending change",
                );
            }
        });
    }
    {
        let weak = window.as_weak();
        let backend = Rc::clone(&backend);
        let selected = Rc::clone(&selected);
        window.on_refresh_displays(move || {
            if let Some(window) = weak.upgrade() {
                set_view(
                    &window,
                    &backend.borrow(),
                    *selected.borrow(),
                    "Display state refreshed",
                    "No pending change",
                );
            }
        });
    }
    {
        let weak = window.as_weak();
        let backend = Rc::clone(&backend);
        let selected = Rc::clone(&selected);
        let snapshot = Rc::clone(&snapshot);
        window.on_apply_mode(move || {
            let index = *selected.borrow();
            let target = backend
                .borrow()
                .enumerate()
                .get(index)
                .map(|d| d.id.clone());
            let Some(target) = target else {
                return;
            };
            let Some(mode) = backend
                .borrow()
                .enumerate()
                .get(index)
                .and_then(|d| d.supported_modes.get(1))
                .cloned()
            else {
                return;
            };
            *snapshot.borrow_mut() = Some(backend.borrow().snapshot());
            let result = backend.borrow_mut().set_mode(&target, &mode);
            if let Some(window) = weak.upgrade() {
                if result.is_ok() {
                    set_view(
                        &window,
                        &backend.borrow(),
                        index,
                        "Mode applied temporarily · confirm within 15 seconds",
                        &format!(
                            "Pending: {} · {}×{} at {:.0} Hz → confirm or revert",
                            target.key(),
                            mode.width,
                            mode.height,
                            mode.refresh_hz()
                        ),
                    );
                    let weak: Weak<MainWindow> = window.as_weak();
                    slint::Timer::single_shot(Duration::from_secs(15), move || {
                        if let Some(window) = weak.upgrade() {
                            window.invoke_revert_changes();
                        }
                    });
                } else {
                    set_view(
                        &window,
                        &backend.borrow(),
                        index,
                        "Mode rejected; current state was re-read",
                        "No pending change",
                    );
                }
            }
        });
    }
    {
        let weak = window.as_weak();
        let backend = Rc::clone(&backend);
        let selected = Rc::clone(&selected);
        let snapshot = Rc::clone(&snapshot);
        window.on_revert_changes(move || {
            if let Some(saved) = snapshot.borrow_mut().take() {
                let _ = backend.borrow_mut().restore(&saved);
            }
            if let Some(window) = weak.upgrade() {
                set_view(
                    &window,
                    &backend.borrow(),
                    *selected.borrow(),
                    "Previous display configuration restored",
                    "No pending change",
                );
            }
        });
    }
    {
        let weak = window.as_weak();
        let backend = Rc::clone(&backend);
        let selected = Rc::clone(&selected);
        let snapshot = Rc::clone(&snapshot);
        window.on_keep_changes(move || {
            snapshot.borrow_mut().take();
            if let Some(window) = weak.upgrade() {
                set_view(
                    &window,
                    &backend.borrow(),
                    *selected.borrow(),
                    "Changes kept after confirmation",
                    "No pending change",
                );
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_show_profiles(move || {
            if let Some(window) = weak.upgrade() {
                window.set_status("Profiles preview is ready; choose a saved profile to inspect its target and actions".into());
            }
        });
    }
    window.run()?;
    Ok(())
}
