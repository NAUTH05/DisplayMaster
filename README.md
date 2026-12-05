# DisplayMaster

DisplayMaster is migrating from the original Python/Tkinter utility to a native Rust desktop application. The native target uses Rust stable, Slint, and generated bindings from Microsoft's `windows` crate. The Python application remains available while the migration is validated on real Windows hardware.

## Run and build

From PowerShell in this directory:

```powershell
# Native Slint application
cargo run

# Native regression suite (uses the fake display/device backend)
cargo test

# Formatting and lint checks
cargo fmt --check
cargo clippy --all-targets -- -D warnings

# Windowed release executable (no console window)
cargo build --release --features windows-integration
Copy-Item .\target\release\displaymaster.exe .\DisplayMaster.exe -Force

# Legacy migration UI
python .\main.py
```

`build.bat` runs the format check, Clippy, tests, and release build, then copies `target\release\displaymaster.exe` to `DisplayMaster.exe`. The Rust executable runs as a standard user. The native UI currently uses the fake backend; protected device operations and per-operation elevation remain to be implemented.

## Manual Windows checklist

- Use one monitor and apply a supported mode; verify the current state is re-read after the change.
- Dock a laptop with one external monitor; verify both targets remain distinguishable after refresh.
- Connect two monitors with the same model name; select each from the map and keyboard list and confirm the target identity shown in the detail card.
- Test Extend and per-monitor Clone with three displays; verify A and B clone while C stays extended.
- Cancel a UAC prompt and confirm the app stays open with an accurate status.
- Apply a disruptive mode, wait through the 15-second confirmation countdown, and verify the previous configuration is restored on timeout.
- Unplug a monitor during the countdown and verify recovery reports the rollback result.
- Open Profiles and verify No change, Enable, and Disable survive save, restart, edit, and apply. Confirm missing devices and unsupported modes are shown before applying.
- In Advanced devices, verify ghost cleanup is offered only for a verified non-present PnP instance and that the exact instance ID is displayed.

The automated suite never changes the host display configuration or removes hardware; it uses the fake backend.

The current native UI runs against the fake backend while the generated Windows display-path query is integrated. The existing Python UI remains the hardware-backed path during this migration; real Windows validation is required before replacing it as the default launcher.
