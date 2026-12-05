//! Windows display-path adapter.  All bindings come from the `windows` crate;
//! no copied Win32 structs or hand-written constants are used here.

use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, SetDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    QDC_ONLY_ACTIVE_PATHS, SDC_ALLOW_CHANGES, SDC_APPLY, SDC_USE_SUPPLIED_DISPLAY_CONFIG,
};

pub fn query_active_paths(
) -> windows::core::Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let mut path_count = 0u32;
    let mut mode_count = 0u32;
    unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            .ok()?;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
        .ok()?;
    }
    paths.truncate(path_count as usize);
    modes.truncate(mode_count as usize);
    Ok((paths, modes))
}

pub fn apply_paths(
    paths: &mut [DISPLAYCONFIG_PATH_INFO],
    modes: &mut [DISPLAYCONFIG_MODE_INFO],
) -> windows::core::Result<()> {
    unsafe {
        let result = SetDisplayConfig(
            Some(paths),
            Some(modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        );
        if result == 0 {
            Ok(())
        } else {
            Err(windows::core::Error::from_win32())
        }
    }
}

/// Fetch adapter/target identity for a path using the documented device-info
/// query.  Callers fill the generated header with the appropriate GET_* type.
pub fn query_device_info(
    header: &mut DISPLAYCONFIG_DEVICE_INFO_HEADER,
) -> windows::core::Result<()> {
    let result =
        unsafe { DisplayConfigGetDeviceInfo(header as *mut DISPLAYCONFIG_DEVICE_INFO_HEADER) };
    if result == 0 {
        Ok(())
    } else {
        Err(windows::core::Error::from_win32())
    }
}
