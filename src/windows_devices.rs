//! SetupAPI inventory and exact-instance advanced device operations.
use super::{from_wide, wide, NativeError};
use crate::PnpInstanceId;
use std::{collections::BTreeSet, mem::size_of, thread, time::Duration};
use windows::{
    core::{Error as WinError, PCWSTR},
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_NO_MORE_ITEMS,
            ERROR_PRIVILEGE_NOT_HELD, HWND, WAIT_OBJECT_0,
        },
        System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
        UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
    },
};
#[derive(Clone, Debug)]
pub struct PnpDevice {
    pub instance_id: PnpInstanceId,
    pub name: String,
    pub present: bool,
    pub enabled: bool,
    pub problem_code: Option<u32>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PnpAction {
    Enable,
    Disable,
    RemoveGhost,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PnpActionStatus {
    Success,
    Cancelled,
    RequiresRestart,
    Failure,
}
#[derive(Clone, Debug)]
pub struct PnpActionResult {
    pub instance_id: PnpInstanceId,
    pub action: PnpAction,
    pub status: PnpActionStatus,
    pub message: String,
}
struct DeviceSet(HDEVINFO);
impl Drop for DeviceSet {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}
fn info() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    }
}
fn get_set(present: bool) -> Result<DeviceSet, NativeError> {
    let flags = if present {
        DIGCF_PRESENT
    } else {
        SETUP_DI_GET_CLASS_DEVS_FLAGS(0)
    };
    Ok(DeviceSet(unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_MONITOR),
            PCWSTR::null(),
            HWND::default(),
            flags,
        )
    }?))
}
fn instance(set: &DeviceSet, data: &SP_DEVINFO_DATA) -> Result<String, NativeError> {
    let mut needed = 0;
    let _ = unsafe { SetupDiGetDeviceInstanceIdW(set.0, data, None, Some(&mut needed)) };
    if needed == 0 {
        return Err(NativeError("monitor instance ID has zero length".into()));
    }
    let mut buffer = vec![0u16; needed as usize];
    unsafe { SetupDiGetDeviceInstanceIdW(set.0, data, Some(&mut buffer), None) }?;
    Ok(from_wide(&buffer).to_uppercase())
}
fn property(
    set: &DeviceSet,
    data: &SP_DEVINFO_DATA,
    key: SETUP_DI_REGISTRY_PROPERTY,
) -> Option<String> {
    let mut buffer = vec![0u8; 2048];
    unsafe { SetupDiGetDeviceRegistryPropertyW(set.0, data, key, None, Some(&mut buffer), None) }
        .ok()?;
    let words: Vec<_> = buffer
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    Some(from_wide(&words))
}
fn enumerate_set(set: &DeviceSet) -> Result<Vec<SP_DEVINFO_DATA>, NativeError> {
    let mut entries = Vec::new();
    for index in 0..10000 {
        let mut data = info();
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut data) } {
            Ok(()) => entries.push(data),
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => return Ok(entries),
            Err(e) => return Err(e.into()),
        }
    }
    Err(NativeError(
        "monitor inventory exceeded the safety bound".into(),
    ))
}
pub(super) fn enumerate_devices() -> Result<Vec<PnpDevice>, NativeError> {
    let present = get_set(true)?;
    let present_ids: BTreeSet<_> = enumerate_set(&present)?
        .iter()
        .map(|d| instance(&present, d))
        .collect::<Result<_, _>>()?;
    let all = get_set(false)?;
    let mut devices = Vec::new();
    for data in enumerate_set(&all)? {
        let id = instance(&all, &data)?;
        let mut status = CM_DEVNODE_STATUS_FLAGS(0);
        let mut problem = CM_PROB(0);
        let result = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, data.DevInst, 0) };
        if present_ids.contains(&id) && result != CR_SUCCESS {
            return Err(NativeError(format!(
                "cannot verify status for present monitor {id}: Configuration Manager {}",
                result.0
            )));
        }
        let problem_code = (result == CR_SUCCESS).then_some(problem.0);
        devices.push(PnpDevice {
            instance_id: PnpInstanceId::from(id.clone()),
            name: property(&all, &data, SPDRP_FRIENDLYNAME)
                .or_else(|| property(&all, &data, SPDRP_DEVICEDESC))
                .unwrap_or_else(|| id.clone()),
            present: present_ids.contains(&id),
            enabled: present_ids.contains(&id)
                && result == CR_SUCCESS
                && problem != CM_PROB_DISABLED,
            problem_code,
        });
    }
    devices.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    Ok(devices)
}
pub(super) fn instance_for_interface(path: &str) -> Result<String, NativeError> {
    let set = DeviceSet(unsafe { SetupDiCreateDeviceInfoList(None, HWND::default()) }?);
    let path = wide(path);
    let mut interface = SP_DEVICE_INTERFACE_DATA {
        cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
        ..Default::default()
    };
    unsafe { SetupDiOpenDeviceInterfaceW(set.0, PCWSTR(path.as_ptr()), 0, Some(&mut interface)) }?;
    let mut data = info();
    // SetupAPI fills the device-info output even when the optional path buffer
    // is omitted. Insufficient buffer is expected; the instance query verifies it.
    let _ = unsafe {
        SetupDiGetDeviceInterfaceDetailW(set.0, &interface, None, 0, None, Some(&mut data))
    };
    instance(&set, &data)
}
fn exact_device(id: &PnpInstanceId) -> Result<(DeviceSet, SP_DEVINFO_DATA), WinError> {
    let set = get_set(false)
        .map_err(|e| WinError::new(windows::core::HRESULT(0x80004005u32 as i32), e.to_string()))?;
    let mut data = info();
    let text = wide(id.as_ref());
    unsafe {
        SetupDiOpenDeviceInfoW(
            set.0,
            PCWSTR(text.as_ptr()),
            HWND::default(),
            0,
            Some(&mut data),
        )
    }?;
    let actual = instance(&set, &data)
        .map_err(|e| WinError::new(windows::core::HRESULT(0x80004005u32 as i32), e.to_string()))?;
    if !actual.eq_ignore_ascii_case(id.as_ref()) {
        return Err(WinError::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            "PnP identity changed",
        ));
    }
    Ok((set, data))
}
fn native_action(id: &PnpInstanceId, action: PnpAction) -> Result<bool, WinError> {
    let (set, data) = exact_device(id)?;
    match action {
        PnpAction::Enable | PnpAction::Disable => {
            let params = SP_PROPCHANGE_PARAMS {
                ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                    cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                    InstallFunction: DIF_PROPERTYCHANGE,
                },
                StateChange: if action == PnpAction::Enable {
                    DICS_ENABLE
                } else {
                    DICS_DISABLE
                },
                Scope: DICS_FLAG_CONFIGSPECIFIC,
                HwProfile: 0,
            };
            unsafe {
                SetupDiSetClassInstallParamsW(
                    set.0,
                    Some(&data),
                    Some(&params.ClassInstallHeader),
                    size_of::<SP_PROPCHANGE_PARAMS>() as u32,
                )?;
                SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, set.0, Some(&data))?;
            }
        }
        PnpAction::RemoveGhost => {
            let params = SP_REMOVEDEVICE_PARAMS {
                ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                    cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                    InstallFunction: DIF_REMOVE,
                },
                Scope: DI_REMOVEDEVICE_GLOBAL,
                HwProfile: 0,
            };
            unsafe {
                SetupDiSetClassInstallParamsW(
                    set.0,
                    Some(&data),
                    Some(&params.ClassInstallHeader),
                    size_of::<SP_REMOVEDEVICE_PARAMS>() as u32,
                )?;
                SetupDiCallClassInstaller(DIF_REMOVE, set.0, Some(&data))?;
            }
        }
    }
    let mut params = SP_DEVINSTALL_PARAMS_W {
        cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
        ..Default::default()
    };
    // Removal can invalidate its devnode; absence verification below remains
    // authoritative when the install-parameter read is no longer available.
    let flags = unsafe { SetupDiGetDeviceInstallParamsW(set.0, Some(&data), &mut params) };
    Ok(flags.is_ok() && params.Flags.0 & (DI_NEEDREBOOT.0 | DI_NEEDRESTART.0) != 0)
}
fn elevated_action(id: &PnpInstanceId, action: PnpAction) -> Result<bool, WinError> {
    if id.as_ref().is_empty()
        || id
            .as_ref()
            .chars()
            .any(|c| c == '"' || c == '\0' || c == '*' || c == '?')
    {
        return Err(WinError::new(
            windows::core::HRESULT(0x80070057u32 as i32),
            "invalid exact device instance",
        ));
    }
    let verb = wide("runas");
    let executable = std::env::current_exe()
        .map_err(|e| WinError::new(windows::core::HRESULT(0x80004005u32 as i32), e.to_string()))?;
    let file = wide(&executable.to_string_lossy());
    let command = match action {
        PnpAction::Enable => "enable",
        PnpAction::Disable => "disable",
        PnpAction::RemoveGhost => "remove-ghost",
    };
    let parameters = wide(&format!(
        "--displaymaster-device {command} \"{}\"",
        id.as_ref()
    ));
    let mut execution = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut execution) }?;
    if execution.hProcess.is_invalid() {
        return Err(WinError::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            "elevated operation returned no process handle",
        ));
    }
    // Keep this worker reserved until the helper exits. Returning on a timeout
    // would permit a late device write to race with a rollback or a new command.
    let wait = unsafe { WaitForSingleObject(execution.hProcess, INFINITE) };
    let mut code = 0;
    let result = if wait == WAIT_OBJECT_0 {
        unsafe { GetExitCodeProcess(execution.hProcess, &mut code) }
    } else {
        Err(WinError::new(
            windows::core::HRESULT(0x800705B4u32 as i32),
            "could not wait for the elevated device helper; refresh before retrying",
        ))
    };
    let _ = unsafe { CloseHandle(execution.hProcess) };
    result?;
    if code == 0 {
        Ok(false)
    } else if code == 3010 {
        Ok(true)
    } else {
        Err(WinError::new(
            windows::core::HRESULT::from_win32(code),
            format!("elevated device helper returned {code}; requested state was not verified"),
        ))
    }
}

/// Run before starting the UI. The elevated helper repeats identity, presence,
/// and surviving-display checks after UAC, then exits without opening a window.
pub fn run_device_helper_from_args() -> Option<i32> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--displaymaster-device") {
        return None;
    }
    let Some((id, action)) = parse_helper_args(&args) else {
        return Some(87);
    };
    let result = perform_action_inner(&id, action, false);
    Some(match result.status {
        PnpActionStatus::Success => 0,
        PnpActionStatus::RequiresRestart => 3010,
        PnpActionStatus::Cancelled => 1223,
        PnpActionStatus::Failure => 1,
    })
}
fn parse_helper_args(args: &[String]) -> Option<(PnpInstanceId, PnpAction)> {
    if args.len() != 3 || args[0] != "--displaymaster-device" {
        return None;
    }
    let action = match args[1].as_str() {
        "enable" => PnpAction::Enable,
        "disable" => PnpAction::Disable,
        "remove-ghost" => PnpAction::RemoveGhost,
        _ => return None,
    };
    let id = &args[2];
    if id.is_empty()
        || id.ends_with('\\')
        || id
            .chars()
            .any(|c| c == '"' || c == '\0' || c == '*' || c == '?')
    {
        return None;
    }
    Some((PnpInstanceId::from(id.to_uppercase()), action))
}
pub(super) fn perform_action(id: &PnpInstanceId, action: PnpAction) -> PnpActionResult {
    perform_action_inner(id, action, true)
}
fn perform_action_inner(
    id: &PnpInstanceId,
    action: PnpAction,
    allow_elevation: bool,
) -> PnpActionResult {
    let finish = |status, message| PnpActionResult {
        instance_id: id.clone(),
        action,
        status,
        message,
    };
    let inventory = match enumerate_devices() {
        Ok(d) => d,
        Err(e) => return finish(PnpActionStatus::Failure, e.to_string()),
    };
    let Some(device) = inventory
        .iter()
        .find(|d| d.instance_id.as_ref().eq_ignore_ascii_case(id.as_ref()))
    else {
        return finish(
            PnpActionStatus::Failure,
            "exact device instance no longer exists".into(),
        );
    };
    if action == PnpAction::RemoveGhost && device.present {
        return finish(
            PnpActionStatus::Failure,
            "ghost cleanup refused: this exact device is present".into(),
        );
    }
    if action != PnpAction::RemoveGhost && !device.present {
        return finish(
            PnpActionStatus::Failure,
            "device is physically absent".into(),
        );
    }
    if (action == PnpAction::Enable && device.enabled)
        || (action == PnpAction::Disable && !device.enabled)
    {
        return finish(
            PnpActionStatus::Success,
            format!("{action:?} already verified for {}", id.as_ref()),
        );
    }
    if action == PnpAction::Disable {
        let displays = match super::read_inventory() {
            Ok(d) => d.targets,
            Err(e) => {
                return finish(
                    PnpActionStatus::Failure,
                    format!("cannot verify a surviving display: {e}"),
                )
            }
        };
        if !displays.iter().any(|t| {
            t.state.usable()
                && !t.state.id.pnp.as_ref().is_empty()
                && !t.state.id.pnp.as_ref().eq_ignore_ascii_case(id.as_ref())
        }) {
            return finish(
                PnpActionStatus::Failure,
                "operation would leave no verified usable display".into(),
            );
        }
    }
    if action == PnpAction::RemoveGhost
        && enumerate_devices().map_or(true, |items| {
            items
                .iter()
                .any(|d| d.instance_id.as_ref().eq_ignore_ascii_case(id.as_ref()) && d.present)
        })
    {
        return finish(
            PnpActionStatus::Failure,
            "ghost presence changed before removal; refresh and retry".into(),
        );
    }
    let operation = match native_action(id, action) {
        Err(e)
            if allow_elevation
                && (e.code() == ERROR_ACCESS_DENIED.to_hresult()
                    || e.code() == ERROR_PRIVILEGE_NOT_HELD.to_hresult()) =>
        {
            elevated_action(id, action)
        }
        result => result,
    };
    match operation {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => finish(
            PnpActionStatus::Cancelled,
            "UAC was cancelled; no elevated operation was started".into(),
        ),
        Err(e) => finish(PnpActionStatus::Failure, e.to_string()),
        Ok(restart) => {
            for _ in 0..10 {
                let after = match enumerate_devices() {
                    Ok(d) => d,
                    Err(e) => {
                        return finish(
                            PnpActionStatus::Failure,
                            format!("operation completed but verification failed: {e}"),
                        )
                    }
                };
                let exact = after
                    .iter()
                    .find(|d| d.instance_id.as_ref().eq_ignore_ascii_case(id.as_ref()));
                let verified = match action {
                    PnpAction::Enable => exact.is_some_and(|d| d.present && d.enabled),
                    PnpAction::Disable => exact.is_some_and(|d| d.present && !d.enabled),
                    PnpAction::RemoveGhost => exact.is_none(),
                };
                if verified {
                    return finish(
                        PnpActionStatus::Success,
                        format!("{action:?} verified for {}", id.as_ref()),
                    );
                }
                thread::sleep(Duration::from_millis(100));
            }
            if restart {
                finish(
                    PnpActionStatus::RequiresRestart,
                    "Windows requires a restart before the requested device state takes effect"
                        .into(),
                )
            } else {
                finish(
                    PnpActionStatus::Failure,
                    "operation returned but the requested device state was not verified".into(),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(action: &str, id: &str) -> Vec<String> {
        vec!["--displaymaster-device".into(), action.into(), id.into()]
    }
    #[test]
    fn helper_preserves_exact_instance_identity() {
        let (id, action) = parse_helper_args(&args("enable", "DISPLAY\\ABC123\\UID42")).unwrap();
        assert_eq!(id.as_ref(), "DISPLAY\\ABC123\\UID42");
        assert_eq!(action, PnpAction::Enable);
        assert_ne!(id.as_ref(), "DISPLAY\\ABC123\\UID43");
    }
    #[test]
    fn helper_rejects_wildcards_and_extra_arguments() {
        assert!(parse_helper_args(&args("disable", "DISPLAY\\ABC123\\*")).is_none());
        assert!(parse_helper_args(&args("remove-ghost", "DISPLAY\\ABC123\\UID42\"")).is_none());
        assert!(parse_helper_args(&args("unknown", "DISPLAY\\ABC123\\UID42")).is_none());
        let mut extra = args("enable", "DISPLAY\\ABC123\\UID42");
        extra.push("unexpected".into());
        assert!(parse_helper_args(&extra).is_none());
    }
}
