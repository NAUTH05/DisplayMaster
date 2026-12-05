# Windows migration verification — December 5, 2026

Work continued from clean `main` at `8664258`. A fetch before delivery confirmed `origin/main` still matched that baseline. The existing ignored root `DisplayMaster.exe` and `display_profiles.json` were preserved. The native build is a separate artifact under `target\release`.

Implemented and covered by regressions:

- Python batch operations fail closed on failed/unknown PnP or active-path enumeration. Replacement Enable must succeed and a fresh usable Windows display path must resolve to that exact replacement before any Disable. Tests assert no Disable on enumeration failure, Enable failure, nonzero Enable exit, or enabled PnP state without an active replacement path.
- Native pending operations own an opaque ID, snapshot, and deadline. Keep/Revert consume that generation; stale callbacks cannot affect later operations and overlapping unconfirmed writes are refused. The Apply A → Keep A → Apply B → stale A timeout regression passes. Restoration is verified against fresh state, including native CCD/PnP/persistence state, before reporting success. Restore failures remain visible and prevent an implicit successful close.
- Production startup/Refresh use real Windows discovery. Stable adapter/target/interface/PnP identity drives selection, map, list, current mode, and full driver-supported mode picker. The fake backend requires tests or explicit `--demo`.
- Mode Apply, primary, extend, per-pair clone, software disconnect/reconnect, persisted profile create/edit/preview/apply/delete, and exact-instance advanced PnP actions are connected through the operation protections. Changes return structured/per-device results and re-read Windows state. Ghost removal is separately authorized, restricted to verified absent devices, and explicitly irreversible.
- Profile loading is read-only. Existing portable/legacy stores are reused; otherwise shortcut launches use `%LOCALAPPDATA%\DisplayMaster\display_profiles.json`. Explicit Save creates missing parent directories. Malformed/unreadable stores surface errors; malformed data is not replaced. The UI separates a new draft from a saved entry, and keeps result/restore status visible while page content scrolls.

The first failing command was `cargo test --all-targets --features windows-integration` with the original GNU-host toolchain. Its first import-library failure was in `windows-threading`:

```text
C:\MinGW\bin\dlltool.exe -d C:\New_System_Content_Folder\Desktop\System_APP\Resolution_Monitor\target\debug\build\windows-threading/61ab2abbdfacb0e1\out\rustcGFjsNz\kernel32.dll_imports.def -D kernel32.dll -l C:\New_System_Content_Folder\Desktop\System_APP\Resolution_Monitor\target\debug\build\windows-threading/61ab2abbdfacb0e1\out\rustcGFjsNz\kernel32.dll_imports.lib -m i386:x86-64 -f --64 --no-leading-underscore --temp-prefix kernel32.dll
C:\MinGW\bin\dlltool.exe: Can't create .lib file: ...kernel32.dll_imports.lib: Invalid bfd target
```

`C:\MinGW\bin\dlltool.exe` was Binutils 2.28 (2017). Its BFD target listing contained 32-bit targets and lacked x86-64 support. PATH selected that tool for an x86-64 import-library request. A check using the installed x86-64 WinLibs GNU tools subsequently passed. The project now selects `stable-x86_64-pc-windows-msvc` with Rustfmt and Clippy in `rust-toolchain.toml`.

The initial MSVC attempt reported `link.exe not found`. The successful build used Rust 1.100.1 for `x86_64-pc-windows-msvc`, Microsoft's MSVC 14.44 toolset and Windows SDK 10.0.26100.0, staged in a process-local toolchain environment. Compiler payload hashes and Microsoft signatures were checked, and a small Windows C program compiled, linked, and ran before Cargo validation. For a permanent setup, install Visual Studio C++ Build Tools and a Windows SDK as described in the README.

Commands executed from the repository in PowerShell:

```powershell
# Environment used for this machine's successful MSVC build
. "$env:TEMP\displaymaster-portable-msvc\enter-msvc.ps1"
$cargoExe = 'C:\Users\NAUTH\.cargo\bin\cargo.exe'

& $cargoExe fmt --check
& $cargoExe clippy --all-targets --features windows-integration -- -D warnings
& $cargoExe test --all-targets --features windows-integration
python -m unittest discover -s tests -v
& $cargoExe build --release --features windows-integration

& .\target\release\displaymaster.exe --discovery-smoke target\verification\release-discovery.json
& .\target\release\displaymaster.exe --discovery-smoke target\verification\release-ui-smoke.json --smoke-ui --profiles C:\New_System_Content_Folder\Desktop\System_APP\Resolution_Monitor\display_profiles.json
Get-FileHash .\target\release\displaymaster.exe -Algorithm SHA256
```

| Check | Observed result |
| --- | --- |
| Formatting | Passed |
| Production-feature Clippy, warnings denied | Passed |
| Production-feature Rust tests | 70 passed: 51 library tests and 19 application/path tests; no failures or ignored tests |
| Python mocked regressions | 16 passed |
| MSVC production release build | Passed |
| Executable PE header | AMD64 (`0x8664`), Windows GUI subsystem (`2`) |
| Real release discovery and timed UI/Refresh smoke | 3 active targets, 5 PnP entries, supported mode counts 95/37/192, `demo=false`, `mutations_dispatched=0` |
| Display state before/after timed smoke | Exact identities, modes, positions, connections, enabled/primary state and clone groups unchanged |
| Existing legacy executable/profile preservation | Hash comparisons unchanged |

The timed GUI process writes its report asynchronously; report validation was performed after the process exited and the report existed. No native display/PnP mutations were used for automated validation. Mutation regressions use the fake backend or mocks.

The actual release window was also launched and inspected on the interactive Windows desktop. Its map/list showed three real targets, including position `(-1920, -174)` and a `144.003 Hz` mode. Selecting that target, then Refresh, retained the same exact identity and current mode. The supported-mode popup contained real driver modes. Profiles and Advanced opened with exact PnP identities, and Keep/Revert stayed disabled with no pending change. A final shortcut-style launch confirmed the local-app-data profile path, the explicit new-draft chooser entry, and disabled Apply/Delete when no saved entry was selected. The status panel was visually checked after fixing clipping. The application was closed without applying a display or device change.

Native artifact:

```text
Path: C:\New_System_Content_Folder\Desktop\System_APP\Resolution_Monitor\target\release\displaymaster.exe
Size: 15,660,544 bytes
SHA-256: 8CBA306BC7E90EC4227FA466BFBDCFBD8C98AD97A24AF945D75B32F77362D5F2
```

Detailed build/test logs and read-only JSON reports remain locally under `target\verification` (ignored generated files).

Hardware validation still required:

- Real mode/color-depth/refresh changes, primary/extend/disconnect/reconnect, Keep persistence, timeout/manual Revert, closing while pending, and confirmation visibility on a surviving display.
- Same-adapter A/B cloning with C still extended, driver validation failures, docking/undocking, two identical panels, and hot-unplug during confirmation/restore.
- Real profile Enable/Disable combinations, native partial failures, restart requirements, UAC cancellation, last-usable-display protections, and controlled ghost cleanup.
- Restore failure presentation/recovery on actual hardware, and Windows scaling/keyboard/resize checks at 100%, 125%, and 150%.

Known parity limits: cross-adapter per-pair cloning is explicitly rejected. Global Windows projection presets (PC screen only, Duplicate all, Second screen only) have not been added to the native UI. The Python application and legacy executable remain available during migration; this build does not establish complete hardware-validated replacement parity.
