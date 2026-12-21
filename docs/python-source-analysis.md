# Source analysis and rewrite scope

Baseline: `cd9e2f932d84521acf6a499084d9f6115cdb1c1e`, the repository's initial Python commit. The new branch descends directly from this commit. Neither subsequent Rust commit is an ancestor. The Python files remain solely as the reference implementation; Rust builds never execute or bundle them.

## Original modules

- `main.py`: Tk root, four navigation tabs, palette-based sidebar, administrator status and elevation.
- `engines.py`: ctypes Win32 display enumeration and DEVMODE handling; resolution validation/application; relative primary translation; software detach/reconnect with remembered layouts; position-based duplicate; PowerShell PnP inventory/actions; JSON profile CRUD with legacy monitor disable lists.
- `tabs.py`: mode search/list, profile dialog with numeric fields and per-device actions, monitor bulk actions and uninstall confirmation, topology presets, multi-select operations, phantom filtering and hidden rows.
- `widgets.py`: shared colors, scroll frame, toast, buttons and modal widgets.
- `build.bat` and `DisplayMaster.spec`: PyInstaller one-file GUI executable packaging.

## Rewrite structure

- `src/model.rs`: display/mode/profile/monitor data and fail-closed PnP operation validation.
- `src/native.rs`: Win32 enumeration, driver mode validation, primary translation, software disconnect/reconnect, CCD cloning/projection and desktop recovery snapshots.
- `src/pnp.rs`: SetupAPI inventory, exact-instance Configuration Manager toggles and confirmed ghost removal via pnputil.
- `src/profiles.rs`: compatible JSON persistence, default/portable paths, backup and atomic replacement.
- `src/app.rs`: newly implemented egui interface and serialized Windows worker, saved-layout memory, immediate Apply and error recovery for multi-step operations.
- `build.rs` / `app.manifest`: windowed native executable metadata; normal privileges by default and explicit UAC relaunch.
- `.github/workflows/windows.yml`: tests, compilation, artifact packaging and tag-triggered release upload.

## Differences justified by the Python analysis

The Python display picker keys on adapter labels, which are not unique. The rewrite uses device names and stores PnP instance IDs in new profiles. The Python PnP inventory deduplicates by hardware/model ID, potentially hiding identical monitors; the rewrite preserves all instances. The original duplicate function only changes coordinates; the rewrite uses CCD source sharing for a real clone. The original Disable All can blank all screens; the replacement bulk operation preserves a confirmed primary display. Monitor inventory errors never become an empty successful inventory. Non-present monitor removal requires a fresh absence check.

## Required hardware verification

Automated checks establish compilation and pure logic, not actual driver behavior. Before relying on a configuration change, verify on recoverable Windows hardware:

- Single display: apply a supported mode, wait more than 15 seconds and verify it persists after closing. Check rejection of unsupported custom modes.
- Two displays: primary translation including negative coordinates, disconnect and reconnect to saved positions, all four projection presets.
- Three displays: clone one secondary onto the primary while the third stays extended; same-GPU restriction and global Duplicate.
- Profiles: import old arrays, save/edit/reload, correct exact target, enabled replacement before disable, failure recovery and readonly/malformed storage.
- PnP: UAC cancellation, disabled device enable, secondary disable, last-display guard, timeout, restart-required status, verified ghost removal.
- Hot unplug, docking, identical panels, mixed DPI, driver refusal, and recovery errors with a missing original device.

The utility cannot create GPU custom resolutions; these must already be registered with the display driver, as in the Python source.
