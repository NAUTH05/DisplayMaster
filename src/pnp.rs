//! Windows ships the PnP PowerShell cmdlets used by the original Python engine.
//! Commands run on the worker, with exact IDs, bounded time and checked exit codes.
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
pub fn monitors() -> Result<Vec<Monitor>, String> {
    let script = r#"
      $present = @(Get-PnpDevice -Class Monitor -PresentOnly | ForEach-Object { $_.InstanceId });
      $items = @(Get-PnpDevice -Class Monitor | ForEach-Object {
        $problem = [uint32](Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName 'DEVPKEY_Device_ProblemCode').Data;
        [pscustomobject]@{ instance_id=$_.InstanceId; name=$(if ($_.FriendlyName) {$_.FriendlyName} else {'Unknown monitor'});
          status=[string]$_.Status; enabled=($problem -ne 22); present=($present -contains $_.InstanceId); problem=$problem }
      }); ConvertTo-Json -InputObject $items -Depth 4 -Compress
    "#;
    serde_json::from_str(&powershell(script)?)
        .map_err(|e| format!("Invalid monitor inventory: {e}"))
}
pub fn actions(requested: &BTreeMap<String, MonitorAction>) -> Result<(), String> {
    if !native::admin() {
        return Err("Run as Administrator to enable or disable monitor devices".into());
    }
    let all = monitors()?;
    // Enable replacements first; a later disable still needs a fresh active path.
    let enables: BTreeMap<_, _> = requested
        .iter()
        .filter(|(_, a)| **a == MonitorAction::Enable)
        .map(|(id, a)| (id.clone(), *a))
        .collect();
    validate_monitor_actions(&enables, &all, &native::displays()?)?;
    for (id, _) in enables {
        set_one(&id, true)?;
    }
    let all = monitors()?;
    validate_monitor_actions(requested, &all, &native::displays()?)?;
    for (id, action) in requested {
        if *action == MonitorAction::Disable {
            set_one(id, false)?;
        }
    }
    Ok(())
}
fn set_one(id: &str, enable: bool) -> Result<(), String> {
    let verb = if enable { "Enable" } else { "Disable" };
    powershell(&format!(
        "{verb}-PnpDevice -InstanceId {} -Confirm:$false -ErrorAction Stop",
        literal(id)
    ))?;
    let observed = monitors()?;
    let m = observed
        .iter()
        .find(|m| m.instance_id.eq_ignore_ascii_case(id))
        .ok_or("Monitor disappeared after device operation")?;
    if m.problem == 14 {
        return Err(format!("{id}: Windows requires a restart"));
    }
    if m.enabled != enable {
        return Err(format!(
            "{id}: device state did not change (problem {})",
            m.problem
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
    fn powershell_ids_are_literal() {
        assert_eq!(literal("DISPLAY\\A' ; $(x)"), "'DISPLAY\\A'' ; $(x)'");
    }
}
