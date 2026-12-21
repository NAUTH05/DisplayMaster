# DisplayMaster — Rust rewrite

Windows 10/11 x64 utility for resolution, monitor profiles, device management and desktop topology. This branch starts at the original Python commit **cd9e2f932d84521acf6a499084d9f6115cdb1c1e**. All Rust code was written anew from that Python source; it does not inherit the Rust/Slint implementation on `main`.

## Download and run

Download `DisplayMaster.exe` from this repository's **Releases**. The executable embeds its egui interface and statically links the MSVC runtime. No Python, pip, Slint or installed Rust runtime is needed. Only ghost removal uses Windows PowerShell 5.1 and `pnputil`, included in Windows.

Run normally for display settings. Use **Run as Admin** for enable/disable/uninstall device actions. A cancelled UAC prompt keeps the original application open.

## Features

| Python source feature | New implementation |
| --- | --- |
| Resolution tab | Exact display selection, current mode, sorted unique driver modes, text search, apply with driver validation |
| Profiles tab | New/edit/delete/apply, freely entered resolution/Hz/BPP, per-instance No change/Enable/Disable actions |
| Monitor tab / TrueStretch | Exact PnP instances, status/problem codes, enable/disable, Enable all, Disable secondary monitors |
| Ghost cleanup | Explicit uninstall confirmation; rechecks that the exact device is absent |
| Topology presets | PC screen only, Duplicate, Extend, Second screen only via native Windows projection APIs |
| Per-display topology | Disconnect, reconnect/extend with saved position, make primary, same-GPU duplicate |
| Batch topology / phantom rows | Multi-selection, Disconnect selected, Extend selected, show phantom, hide/show hidden |
| Python/Tkinter styling | New dark egui interface with the same four sections and accent palette |

**Apply takes effect immediately.** Windows checks mode support and saves the selection. There is no confirmation countdown or timed rollback. The status bar reports elapsed time including Windows driver calls. Multi-step changes attempt recovery only if a step fails.

A direct resolution change or mode-only profile on an active display skips device inventory and full driver mode enumeration. Use Refresh to reload the complete list after connecting or disconnecting hardware. Monitor discovery and device toggles use SetupAPI and Configuration Manager. Profiles skip toggles for devices already in the requested state.

Two intentional corrections to the Python behavior: **Disable secondary monitors** preserves a verified active screen instead of blindly disabling every monitor; **Duplicate primary** creates a real same-GPU clone group instead of merely overlapping screen coordinates. Global Duplicate delegates GPU selection to Windows. Every PnP instance is retained, including identical monitor models; devices are not deduplicated by model name.

## Existing profiles

The original JSON array format is supported, including `monitor_actions`, older `disable_monitors`, default 32 BPP and extra timestamp fields. An existing `display_profiles.json` next to the EXE is reused. Otherwise profiles live under `%LOCALAPPDATA%\DisplayMaster\display_profiles.json`. Override with:

```powershell
.\DisplayMaster.exe --profiles 'D:\Settings\display_profiles.json'
```

Saving creates a one-time `.json.bak` copy and atomically replaces the JSON file. Invalid or unreadable data is reported and preserved. New profiles record the exact PnP instance to detect when a display port is reassigned. Legacy profiles use the original `monitor_device` until edited and saved.

## Build

Install Rust and Visual Studio C++ Build Tools with a Windows SDK, then:

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release --target x86_64-pc-windows-msvc
# target\x86_64-pc-windows-msvc\release\displaymaster.exe
```

Or run `build.bat`. Unit tests only exercise serialization, profile storage, quoting and device-operation guards; they do not change the host display or PnP state. A read-only runtime report is available with `DisplayMaster.exe --discovery-smoke report.json --check-current-mode`.

## GitHub build and automatic release

`.github/workflows/windows.yml` runs formatting, Clippy, tests, release compilation and AMD64/GUI PE checks on `windows-2022`. Branch pushes and pull requests upload build artifacts. Pushing a `rust-v*` tag publishes the EXE, ZIP and SHA-256 checksums as a GitHub Release after the checks pass:

```powershell
git tag -a rust-v2.0.1 -m 'DisplayMaster 2.0.1 immediate Apply'
git push origin rust-v2.0.1
```

No personal token or repository secret is required by the workflow; the release job uses GitHub's scoped `GITHUB_TOKEN`. Existing releases and `main` are not replaced.

See [the Python source analysis and hardware checklist](docs/python-source-analysis.md).
