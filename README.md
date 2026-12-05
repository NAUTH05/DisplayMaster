# DisplayMaster

DisplayMaster is migrating from the original Python/Tkinter utility to a native Rust/Slint Windows desktop application. The native application now discovers real Windows display paths by default. The Python application remains available while native write workflows are validated on hardware.

## Run and build

From PowerShell in this directory:

```powershell
# Native Slint application: real Windows discovery, no writes at startup
cargo run --features windows-integration

# Explicit simulated demo (never changes Windows displays)
cargo run -- --demo

# Native regression suite (uses the fake display/device backend)
cargo test --all-targets --features windows-integration
python -m unittest discover -s tests -v

# Formatting and lint checks
cargo fmt --check
cargo clippy --all-targets --features windows-integration -- -D warnings

# Windowed release executable (no console window)
cargo build --release --features windows-integration
& .\target\release\displaymaster.exe

# Read-only discovery report; adds --smoke-ui for a six-second UI/Refresh smoke
& .\target\release\displaymaster.exe --discovery-smoke .\discovery.json

# Legacy migration UI
python .\main.py
```

Native Windows x64 uses the MSVC Rust toolchain selected by `rust-toolchain.toml`. Install Visual Studio C++ Build Tools (Desktop development with C++) and a Windows SDK. `build.bat` runs formatting, production-feature Clippy/tests, Python regression tests, and the release build. It preserves any existing root `DisplayMaster.exe`; the native output is `target\release\displaymaster.exe`. The application runs as a standard user and requests elevation only for a protected PnP operation.

## Native workflows

- Displays shows the real map, current modes, supported mode picker, primary state, positions, and exact adapter/target/PnP identity. Startup and Refresh only read Windows state. Selection follows stable identity across refreshes; missing selections are cleared.
- Apply mode, Primary, Extend, per-pair Clone, and Disconnect/Reconnect use a single pending Keep/Revert operation with its own snapshot and ID. An old timeout cannot affect a newer operation. Unconfirmed changes revert after 15 seconds; restoration is reported only after fresh verification. Close also attempts verified restoration before hiding a pending operation.
- Profiles supports New, editing the name/exact target/mode and per-instance No change/Enable/Disable actions, Save draft, persisted preview, Apply saved, and Delete. Select a target and mode on Displays before saving. Apply reads the saved entry again and checks current hardware; unsaved edits are not applied. An existing `display_profiles.json` in the working directory or next to the executable is reused for portable/legacy compatibility. Otherwise the default is `%LOCALAPPDATA%\DisplayMaster\display_profiles.json`; its directory is created only on Save. Override the path with `--profiles <path>`. Existing legacy profiles are migrated with a backup; malformed files are never silently replaced.
- Advanced shows present and non-present PnP instances, problem codes, and the exact selected instance ID. Enable/Disable uses Keep/Revert; an active, usable surviving Windows display path is required before Disable. Removal is restricted to a verified ghost, requires explicit authorization, and is irreversible. Refresh invalidates the advanced authorization checkbox. Device results, cancellation, restart requirements, and restore failures appear in the status panel.

The legacy Python batch guard also fails closed if monitor inventory or usable Windows path state is unknown. Replacing a display requires successful Enable plus a fresh active Windows path for the replacement before any Disable command is sent; an enabled PnP entry alone does not satisfy this check.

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

Read-only discovery and build validation do not validate disruptive hardware operations. Complete the checklist above on recoverable hardware before replacing the legacy launcher.

Per-pair cloning currently supports targets on the same graphics adapter. Cross-adapter cloning is rejected explicitly. Global Windows projection presets (PC screen only, Duplicate all, and Second screen only) remain a migration parity gap; use the explicit per-target workflows above.

See [the December 5, 2026 Windows verification report](docs/verification-2026-12-05.md) for commands actually run, results, the release artifact hash, and remaining hardware validation.
