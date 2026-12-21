//! Enumerate monitors with SetupAPI and toggle them through Configuration Manager.
//! Only explicit ghost removal launches the system pnputil command via PowerShell.
use crate::{
    model::{Monitor, MonitorAction, validate_monitor_actions},
    native,
};
use std::{
    collections::BTreeMap,
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Devices::DeviceAndDriverInstallation::*,
    Foundation::{ERROR_NO_MORE_ITEMS, GetLastError},
};

pub fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
fn powershell(script: &str) -> Result<String, String> {
    let exe = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let wrapped = format!(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); try {{ {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let mut child = Command::new(exe)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &wrapped,
        ])
        .creation_flags(0x08000000)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().ok_or("Missing PowerShell stdout")?;
    let mut err = child.stderr.take().ok_or("Missing PowerShell stderr")?;
    let stdout = thread::spawn(move || {
        let mut b = vec![];
        out.read_to_end(&mut b).map(|_| b)
    });
    let stderr = thread::spawn(move || {
        let mut b = vec![];
        err.read_to_end(&mut b).map(|_| b)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(30));
    };
    let out = stdout
        .join()
        .map_err(|_| "PowerShell output reader failed")?
        .map_err(|e| e.to_string())?;
    let err = stderr
        .join()
        .map_err(|_| "PowerShell error reader failed")?
        .map_err(|e| e.to_string())?;
    let status = status.ok_or("PowerShell operation timed out after 30 seconds")?;
    if !status.success() {
        return Err(format!(
            "PowerShell {}: {}",
            status,
            String::from_utf8_lossy(&err).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out)
        .trim_start_matches('\u{feff}')
        .trim()
        .to_owned())
}
struct MonitorSet(HDEVINFO);

impl Drop for MonitorSet {
    fn drop(&mut self) {
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn string_from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn device_name(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> String {
    for key in [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC] {
        let mut value = [0u16; 512];
        if unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                data,
                key,
                null_mut(),
                value.as_mut_ptr().cast(),
                size_of_val(&value) as u32,
                null_mut(),
            )
        } != 0
        {
            return string_from_wide(&value);
        }
    }
    "Unknown monitor".into()
}

fn problem_code(node: u32) -> Result<u32, String> {
    let (mut status, mut problem) = (0, 0);
    let code = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) };
    if code != CR_SUCCESS {
        return Err(format!("Cannot read monitor status (CM {code})"));
    }
    Ok(if status & DN_HAS_PROBLEM != 0 {
        problem
    } else {
        0
    })
}

fn enumerate(
    flags: u32,
    mut visit: impl FnMut(HDEVINFO, &SP_DEVINFO_DATA, String) -> Result<(), String>,
) -> Result<(), String> {
    let handle = unsafe { SetupDiGetClassDevsW(&GUID_DEVCLASS_MONITOR, null(), null_mut(), flags) };
    if handle == -1 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let set = MonitorSet(handle);
    for index in 0.. {
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut data) } == 0 {
            let error = unsafe { GetLastError() };
            if error == ERROR_NO_MORE_ITEMS {
                break;
            }
            return Err(format!("Monitor enumeration failed ({error})"));
        }
        let mut id = [0u16; MAX_DEVICE_ID_LEN as usize];
        if unsafe {
            SetupDiGetDeviceInstanceIdW(set.0, &data, id.as_mut_ptr(), id.len() as u32, null_mut())
        } == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        visit(set.0, &data, string_from_wide(&id))?;
    }
    Ok(())
}

pub fn monitors() -> Result<Vec<Monitor>, String> {
    // Query present devices last so a newly attached monitor isn't labeled a ghost.
    let mut devices = BTreeMap::new();
    enumerate(0, |set, data, id| {
        devices.insert(
            id.to_ascii_uppercase(),
            Monitor {
                instance_id: id,
                name: device_name(set, data),
                present: false,
                enabled: false,
                problem: 0,
                status: "Absent".into(),
            },
        );
        Ok(())
    })?;
    enumerate(DIGCF_PRESENT, |_, data, id| {
        let m = devices
            .get_mut(&id.to_ascii_uppercase())
            .ok_or("Monitor list changed. Refresh and retry.")?;
        m.present = true;
        m.problem = problem_code(data.DevInst)?;
        m.enabled = m.problem != CM_PROB_DISABLED;
        m.status = if m.problem == 0 { "OK" } else { "Error" }.into();
        Ok(())
    })?;
    Ok(devices.into_values().collect())
}

fn pending_changes(
    requested: &BTreeMap<String, MonitorAction>,
    all: &[Monitor],
) -> Result<BTreeMap<String, MonitorAction>, String> {
    let mut changes = BTreeMap::new();
    for (id, action) in requested {
        if *action == MonitorAction::None {
            continue;
        }
        let m = all
            .iter()
            .find(|m| m.instance_id.eq_ignore_ascii_case(id) && m.present)
            .ok_or_else(|| format!("Monitor missing or absent: {id}"))?;
        if m.enabled != (*action == MonitorAction::Enable) {
            changes.insert(id.clone(), *action);
        }
    }
    Ok(changes)
}

pub fn actions(requested: &BTreeMap<String, MonitorAction>) -> Result<(), String> {
    let all = monitors()?;
    let changes = pending_changes(requested, &all)?;
    if changes.is_empty() {
        return Ok(());
    }
    if !native::admin() {
        return Err("Run as Administrator to enable or disable monitor devices".into());
    }
    for (id, action) in &changes {
        if *action == MonitorAction::Enable {
            set_one(id, true)?;
        }
    }
    for (id, action) in &changes {
        if *action == MonitorAction::Disable {
            // An enabled replacement may still lack an active desktop path.
            validate_monitor_actions(&changes, &monitors()?, &native::layout()?)?;
            set_one(id, false)?;
        }
    }
    Ok(())
}
fn set_one(id: &str, enable: bool) -> Result<(), String> {
    let mut node = 0;
    let wide: Vec<_> = id.encode_utf16().chain(Some(0)).collect();
    let code = unsafe { CM_Locate_DevNodeW(&mut node, wide.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
    if code != CR_SUCCESS {
        return Err(format!("Cannot locate {id} (CM {code})"));
    }
    let code = unsafe {
        if enable {
            CM_Enable_DevNode(node, 0)
        } else {
            CM_Disable_DevNode(node, CM_DISABLE_PERSIST)
        }
    };
    if code == CR_NEED_RESTART {
        return Err(format!("{id}: Windows requires a restart"));
    }
    if code != CR_SUCCESS {
        return Err(format!("Cannot change {id} (CM {code})"));
    }
    let problem = problem_code(node)?;
    if problem == 14 {
        return Err(format!("{id}: Windows requires a restart"));
    }
    if (problem != CM_PROB_DISABLED) != enable {
        return Err(format!(
            "{id}: device state did not change (problem {problem})"
        ));
    }
    Ok(())
}
pub fn restore(before: &[Monitor]) -> Result<(), String> {
    let now = monitors()?;
    let mut changes = BTreeMap::new();
    for old in before.iter().filter(|m| m.present) {
        let current = now
            .iter()
            .find(|m| m.instance_id.eq_ignore_ascii_case(&old.instance_id))
            .ok_or_else(|| format!("Cannot restore missing PnP device {}", old.instance_id))?;
        if current.enabled != old.enabled {
            changes.insert(
                old.instance_id.clone(),
                if old.enabled {
                    MonitorAction::Enable
                } else {
                    MonitorAction::Disable
                },
            );
        }
    }
    if changes.is_empty() {
        Ok(())
    } else {
        actions(&changes)
    }
}
pub fn restore_enabled(before: &[Monitor]) -> Result<(), String> {
    let now = monitors()?;
    for old in before.iter().filter(|m| m.present && m.enabled) {
        if now
            .iter()
            .any(|m| m.instance_id.eq_ignore_ascii_case(&old.instance_id) && !m.enabled)
        {
            set_one(&old.instance_id, true)?;
        }
    }
    Ok(())
}
pub fn remove(id: &str) -> Result<(), String> {
    if !native::admin() {
        return Err("Run as Administrator to uninstall monitor devices".into());
    }
    let all = monitors()?;
    let m = all
        .iter()
        .find(|m| m.instance_id.eq_ignore_ascii_case(id))
        .ok_or("Monitor no longer exists")?;
    if m.present {
        return Err("Uninstall is available only for non-present ghost monitor entries".into());
    }
    powershell(&format!(
        "& \"$env:SystemRoot\\System32\\pnputil.exe\" /remove-device {}; if ($LASTEXITCODE -ne 0) {{ throw \"pnputil exit code $LASTEXITCODE\" }}",
        literal(id)
    ))?;
    if monitors()?
        .iter()
        .any(|m| m.instance_id.eq_ignore_ascii_case(id))
    {
        return Err("Device still exists; Windows may require a restart".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skip_matching_states_but_reject_missing_targets() {
        let all = [Monitor {
            instance_id: "A".into(),
            name: "Desk".into(),
            present: true,
            enabled: true,
            problem: 0,
            status: "OK".into(),
        }];
        let mut actions = BTreeMap::from([("a".into(), MonitorAction::Enable)]);
        assert!(pending_changes(&actions, &all).unwrap().is_empty());
        actions.insert("a".into(), MonitorAction::Disable);
        assert_eq!(pending_changes(&actions, &all).unwrap(), actions);
        assert!(pending_changes(&actions, &[]).is_err());
    }
    #[test]
    fn powershell_ids_are_literal() {
        assert_eq!(literal("DISPLAY\\A' ; $(x)"), "'DISPLAY\\A'' ; $(x)'");
    }
}
