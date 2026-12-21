//! Win32 display APIs corresponding to the Python ResolutionEngine.
//! All FFI buffers are owned, sized structures from windows-sys.
use crate::model::{Display, Mode};
use std::{
    collections::BTreeSet,
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Devices::Display::*, Graphics::Gdi::*};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
        .trim()
        .into()
}
fn devmode() -> DEVMODEW {
    DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    }
}
fn settings(name: &str, index: u32) -> Option<DEVMODEW> {
    let mut mode = devmode();
    // SAFETY: the name is NUL terminated and mode is an initialized writable DEVMODEW.
    (unsafe { EnumDisplaySettingsW(wide(name).as_ptr(), index, &mut mode) } != 0).then_some(mode)
}
fn mode(dm: &DEVMODEW) -> Mode {
    Mode {
        width: dm.dmPelsWidth,
        height: dm.dmPelsHeight,
        frequency: dm.dmDisplayFrequency,
        bpp: dm.dmBitsPerPel,
    }
}
pub fn displays() -> Result<Vec<Display>, String> {
    inventory(true)
}

/// Only the resolution picker needs the full list of driver modes.
pub fn layout() -> Result<Vec<Display>, String> {
    inventory(false)
}

fn inventory(include_modes: bool) -> Result<Vec<Display>, String> {
    let mut result = vec![];
    for i in 0..256 {
        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if unsafe { EnumDisplayDevicesW(null(), i, &mut dd, 0) } == 0 {
            break;
        }
        let adapter = text(&dd.DeviceString);
        if adapter.is_empty() || dd.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0 {
            continue;
        }
        let name = text(&dd.DeviceName);
        let mut mon = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        unsafe {
            EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut mon, 0);
        }
        let mut interface = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        unsafe {
            EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut interface, 1);
        }
        // EDD_GET_DEVICE_INTERFACE_NAME yields \\?\DISPLAY#model#instance#{guid}.
        // PnP cmdlets require DISPLAY\model\instance, not the legacy MONITOR ID.
        let interface = text(&interface.DeviceID);
        let parts: Vec<_> = interface.trim_start_matches("\\\\?\\").split('#').collect();
        let instance_id = if parts.len() >= 3 {
            parts[..3].join("\\")
        } else {
            String::new()
        };
        let current = settings(&name, ENUM_CURRENT_SETTINGS);
        let pos = current
            .as_ref()
            .map(|m| unsafe { m.Anonymous1.Anonymous2.dmPosition })
            .unwrap_or_default();
        let mut modes = BTreeSet::new();
        if include_modes && dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != 0 {
            for index in 0..16384 {
                let Some(dm) = settings(&name, index) else {
                    break;
                };
                if dm.dmPelsWidth > 0 && dm.dmPelsHeight > 0 {
                    modes.insert(mode(&dm));
                }
            }
        }
        result.push(Display {
            name,
            adapter,
            monitor_name: text(&mon.DeviceString),
            instance_id,
            active: dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != 0,
            primary: dd.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
            mode: current.as_ref().map(mode),
            x: pos.x,
            y: pos.y,
            modes: modes.into_iter().rev().collect(),
        });
    }
    if result.iter().any(|d| d.active && d.mode.is_some()) {
        Ok(result)
    } else {
        Err("Windows did not report an active display. Run in the local desktop session.".into())
    }
}
fn change(name: Option<&str>, dm: Option<&DEVMODEW>, flags: u32) -> Result<(), String> {
    let name = name.map(wide);
    let code = unsafe {
        ChangeDisplaySettingsExW(
            name.as_ref().map_or(null(), |s| s.as_ptr()),
            dm.map_or(null(), |m| m),
            null_mut(),
            flags,
            null(),
        )
    };
    match code {
        DISP_CHANGE_SUCCESSFUL => Ok(()),
        DISP_CHANGE_RESTART => Err("Windows requires a restart for this mode".into()),
        _ => Err(format!("ChangeDisplaySettingsExW failed ({code})")),
    }
}
fn exact(name: &str) -> Result<Display, String> {
    layout()?
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| format!("Display disappeared: {name}"))
}
/// Use only the four fields selected by the user, like the Python DEVMODE.
fn mode_request(requested: Mode) -> Result<DEVMODEW, String> {
    requested.validate()?;
    Ok(DEVMODEW {
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_BITSPERPEL,
        dmPelsWidth: requested.width,
        dmPelsHeight: requested.height,
        dmDisplayFrequency: requested.frequency,
        dmBitsPerPel: requested.bpp,
        ..devmode()
    })
}

pub fn current_mode(name: &str) -> Option<Mode> {
    settings(name, ENUM_CURRENT_SETTINGS).as_ref().map(mode)
}

fn submit_mode(
    requested: Mode,
    mut submit: impl FnMut(&DEVMODEW, u32) -> Result<(), String>,
) -> Result<(), String> {
    let dm = mode_request(requested)?;
    submit(&dm, CDS_TEST)?;
    submit(&dm, CDS_UPDATEREGISTRY)
}

pub fn apply_mode(name: &str, requested: Mode) -> Result<(), String> {
    if current_mode(name).is_none() {
        return Err("Target display is inactive".into());
    }
    submit_mode(requested, |dm, flags| change(Some(name), Some(dm), flags))
}

/// Exercise the same driver check as Apply without submitting a change.
pub fn check_mode(name: &str, requested: Mode) -> Result<(), String> {
    change(Some(name), Some(&mode_request(requested)?), CDS_TEST)
}
pub fn primary(name: &str) -> Result<(), String> {
    let all = layout()?;
    let target = all
        .iter()
        .find(|d| d.name == name && d.active)
        .ok_or("Select an active display")?;
    if target.primary {
        return Ok(());
    }
    for d in all.iter().filter(|d| d.active) {
        let mut dm = settings(&d.name, ENUM_CURRENT_SETTINGS)
            .ok_or("Cannot capture current display settings")?;
        dm.Anonymous1.Anonymous2.dmPosition.x = d.x - target.x;
        dm.Anonymous1.Anonymous2.dmPosition.y = d.y - target.y;
        dm.dmFields = DM_POSITION;
        change(
            Some(&d.name),
            Some(&dm),
            CDS_UPDATEREGISTRY | CDS_NORESET | if d.name == name { CDS_SET_PRIMARY } else { 0 },
        )?;
    }
    change(None, None, 0)?;
    if !exact(name)?.primary {
        return Err("Windows did not change the primary display".into());
    }
    Ok(())
}
pub fn disconnect(names: &[String]) -> Result<(), String> {
    let all = layout()?;
    if !all.iter().any(|d| d.active && !names.contains(&d.name)) {
        return Err("At least one active display must remain".into());
    }
    for name in names {
        let target = all
            .iter()
            .find(|d| &d.name == name)
            .ok_or("Selected display disappeared")?;
        if target.primary {
            return Err("Make another display primary before disconnecting this one".into());
        }
        if !target.active {
            continue;
        }
        let dm = DEVMODEW {
            dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT,
            ..devmode()
        };
        change(Some(name), Some(&dm), CDS_UPDATEREGISTRY | CDS_NORESET)?;
    }
    change(None, None, 0)?;
    if layout()?
        .iter()
        .any(|d| names.contains(&d.name) && d.active)
    {
        return Err("Windows left a selected display active".into());
    }
    Ok(())
}
pub fn extend(names: &[String], saved: &[Display]) -> Result<(), String> {
    for name in names {
        if exact(name)?.active {
            continue;
        }
        let mut dm = settings(name, 0).ok_or("No supported mode for the disconnected display")?;
        let previous = saved
            .iter()
            .find(|d| d.name == *name && d.active && d.mode.is_some());
        let right = layout()?
            .iter()
            .filter(|d| d.active)
            .map(|d| d.x + d.mode.map_or(0, |m| m.width as i32))
            .max()
            .unwrap_or(0);
        dm.Anonymous1.Anonymous2.dmPosition.x = previous.map_or(right, |d| d.x);
        dm.Anonymous1.Anonymous2.dmPosition.y = previous.map_or(0, |d| d.y);
        if let Some(m) = previous.and_then(|d| d.mode) {
            dm.dmPelsWidth = m.width;
            dm.dmPelsHeight = m.height;
            dm.dmDisplayFrequency = m.frequency;
            dm.dmBitsPerPel = m.bpp;
        }
        dm.dmFields =
            DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_BITSPERPEL;
        change(Some(name), Some(&dm), CDS_TEST)?;
        change(Some(name), Some(&dm), CDS_UPDATEREGISTRY)?;
        if !exact(name)?.active {
            return Err(format!("Display did not reconnect: {name}"));
        }
    }
    Ok(())
}

#[derive(Clone)]
struct Config {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}
fn config(flags: u32) -> Result<Config, String> {
    for _ in 0..5 {
        let (mut pc, mut mc) = (0, 0);
        let code = unsafe { GetDisplayConfigBufferSizes(flags, &mut pc, &mut mc) };
        if code != 0 {
            return Err(format!("GetDisplayConfigBufferSizes: {code}"));
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); pc as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mc as usize];
        let mut topology = 0;
        let code = unsafe {
            QueryDisplayConfig(
                flags,
                &mut pc,
                paths.as_mut_ptr(),
                &mut mc,
                modes.as_mut_ptr(),
                if flags == QDC_DATABASE_CURRENT {
                    &mut topology
                } else {
                    null_mut()
                },
            )
        };
        if code == 122 {
            continue;
        }
        if code != 0 {
            return Err(format!("QueryDisplayConfig: {code}"));
        }
        paths.truncate(pc as usize);
        modes.truncate(mc as usize);
        return Ok(Config { paths, modes });
    }
    Err("Display topology changed during enumeration; retry Refresh".into())
}
fn set(c: &Config, flags: u32) -> Result<(), String> {
    if c.paths.is_empty() {
        return Err("Refusing an empty display topology".into());
    }
    let code = unsafe {
        SetDisplayConfig(
            c.paths.len() as u32,
            c.paths.as_ptr(),
            c.modes.len() as u32,
            if c.modes.is_empty() {
                null()
            } else {
                c.modes.as_ptr()
            },
            flags | SDC_USE_SUPPLIED_DISPLAY_CONFIG,
        )
    };
    if code == 0 {
        Ok(())
    } else {
        Err(format!("SetDisplayConfig: {code}"))
    }
}
pub struct Snapshot {
    active: Config,
    database: Config,
    before: Vec<Display>,
}
pub fn snapshot() -> Result<Snapshot, String> {
    Ok(Snapshot {
        active: config(QDC_ONLY_ACTIVE_PATHS)?,
        database: config(QDC_DATABASE_CURRENT)?,
        before: layout()?,
    })
}
pub fn restore(s: &Snapshot) -> Result<(), String> {
    set(&s.database, SDC_VALIDATE)?;
    set(&s.database, SDC_APPLY | SDC_SAVE_TO_DATABASE)?;
    set(&s.active, SDC_VALIDATE)?;
    set(&s.active, SDC_APPLY)?;
    let after = layout()?;
    for before in s.before.iter().filter(|d| d.active) {
        if !after.iter().any(|d| {
            d.name == before.name
                && d.active
                && d.mode == before.mode
                && d.x == before.x
                && d.y == before.y
                && d.primary == before.primary
        }) {
            return Err(format!("Restore could not be verified for {}", before.name));
        }
    }
    if after.iter().filter(|d| d.active).count() != s.before.iter().filter(|d| d.active).count() {
        return Err("Active display count differs after restore".into());
    }
    Ok(())
}
pub fn projection(preset: &str) -> Result<(), String> {
    let topology = match preset {
        "internal" => SDC_TOPOLOGY_INTERNAL,
        "clone" => SDC_TOPOLOGY_CLONE,
        "extend" => SDC_TOPOLOGY_EXTEND,
        "external" => SDC_TOPOLOGY_EXTERNAL,
        _ => return Err("Unknown projection preset".into()),
    };
    for action in [SDC_VALIDATE, SDC_APPLY] {
        let code = unsafe { SetDisplayConfig(0, null(), 0, null(), action | topology) };
        if code != 0 {
            return Err(format!("Projection {preset}: Windows error {code}"));
        }
    }
    layout()?;
    Ok(())
}
fn source_name(p: &DISPLAYCONFIG_PATH_INFO) -> Result<String, String> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: p.sourceInfo.adapterId,
            id: p.sourceInfo.id,
        },
        ..Default::default()
    };
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut source.header) };
    if code == 0 {
        Ok(text(&source.viewGdiDeviceName))
    } else {
        Err(format!("DisplayConfigGetDeviceInfo: {code}"))
    }
}
pub fn duplicate(name: &str) -> Result<(), String> {
    let target = exact(name)?;
    let main = layout()?
        .into_iter()
        .find(|d| d.primary)
        .ok_or("No primary display")?;
    if main.name == target.name {
        return Err("Select a secondary display to duplicate the primary".into());
    }
    let mut c = config(QDC_ONLY_ACTIVE_PATHS)?;
    let source = c
        .paths
        .iter()
        .find(|p| source_name(p).ok().as_deref() == Some(&main.name))
        .copied()
        .ok_or("Primary display path unavailable")?;
    let index = c
        .paths
        .iter()
        .position(|p| source_name(p).ok().as_deref() == Some(name))
        .ok_or("Extend the target before duplicating it")?;
    let p = &mut c.paths[index];
    if p.sourceInfo.adapterId.LowPart != source.sourceInfo.adapterId.LowPart
        || p.sourceInfo.adapterId.HighPart != source.sourceInfo.adapterId.HighPart
    {
        return Err("Per-display duplicate requires the same GPU. Use the Duplicate preset for Windows-managed cloning.".into());
    }
    p.sourceInfo = source.sourceInfo;
    p.targetInfo.Anonymous.modeInfoIdx = u32::MAX;
    set(&c, SDC_VALIDATE | SDC_ALLOW_CHANGES)?;
    set(&c, SDC_APPLY | SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES)?;
    let actual = config(QDC_ONLY_ACTIVE_PATHS)?;
    let matched = actual
        .paths
        .iter()
        .filter(|p| {
            p.sourceInfo.id == source.sourceInfo.id
                && p.sourceInfo.adapterId.LowPart == source.sourceInfo.adapterId.LowPart
                && p.sourceInfo.adapterId.HighPart == source.sourceInfo.adapterId.HighPart
        })
        .count();
    if matched < 2 {
        return Err("Windows did not establish a clone group".into());
    }
    Ok(())
}
pub fn admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}
pub fn elevate(profiles: &std::path::Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let profiles = std::path::absolute(profiles).map_err(|e| e.to_string())?;
    let parameters = wide(&format!("--profiles \"{}\"", profiles.display()));
    let result = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            null_mut(),
            wide("runas").as_ptr(),
            wide(&exe.to_string_lossy()).as_ptr(),
            parameters.as_ptr(),
            null(),
            1,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err("Elevation cancelled or could not be started".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_apply_persists_once_after_driver_test() {
        let mut calls = Vec::new();
        let requested = Mode {
            frequency: 180,
            ..Mode::default()
        };
        submit_mode(requested, |dm, flags| {
            assert_eq!(mode(dm), requested);
            assert_eq!(dm.dmFields & DM_POSITION, 0);
            calls.push(flags);
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, [CDS_TEST, CDS_UPDATEREGISTRY]);
    }

    #[test]
    fn driver_rejection_stops_before_registry_write() {
        let mut calls = Vec::new();
        let result = submit_mode(Mode::default(), |_, flags| {
            calls.push(flags);
            Err("unsupported".into())
        });
        assert!(result.is_err());
        assert_eq!(calls, [CDS_TEST]);
    }
}
