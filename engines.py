import ctypes, subprocess, json, os, sys, shutil, tempfile
from datetime import datetime

# ── Admin ─────────────────────────────────────────────────────────────
def is_admin():
    try: return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except: return False

def elevate():
    ctypes.windll.shell32.ShellExecuteW(None,"runas",sys.executable," ".join(f'"{a}"' for a in sys.argv),None,1)
    sys.exit(0)

# ── WinAPI structs ─────────────────────────────────────────────────────
ENUM_CURRENT = 0xFFFFFFFF
DM_PELSWIDTH=0x80000; DM_PELSHEIGHT=0x100000
DM_BITSPERPEL=0x40000; DM_FREQ=0x400000; DM_POSITION=0x20
CDS_TEST=2; CDS_UPDATEREGISTRY=1; CDS_NORESET=0x10000000; CDS_SET_PRIMARY=0x10
DISP_CHANGE_SUCCESSFUL=0; DISP_CHANGE_RESTART=1
DD_ACTIVE=1; DD_PRIMARY=4; DD_ATTACHED=2

class DEVMODE(ctypes.Structure):
    _fields_=[
        ("dmDeviceName",ctypes.c_wchar*32),("dmSpecVersion",ctypes.c_ushort),
        ("dmDriverVersion",ctypes.c_ushort),("dmSize",ctypes.c_ushort),
        ("dmDriverExtra",ctypes.c_ushort),("dmFields",ctypes.c_ulong),
        ("dmPositionX",ctypes.c_long),("dmPositionY",ctypes.c_long),
        ("dmDisplayOrientation",ctypes.c_ulong),("dmDisplayFixedOutput",ctypes.c_ulong),
        ("dmColor",ctypes.c_short),("dmDuplex",ctypes.c_short),
        ("dmYResolution",ctypes.c_short),("dmTTOption",ctypes.c_short),
        ("dmCollate",ctypes.c_short),("dmFormName",ctypes.c_wchar*32),
        ("dmLogPixels",ctypes.c_ushort),("dmBitsPerPel",ctypes.c_ulong),
        ("dmPelsWidth",ctypes.c_ulong),("dmPelsHeight",ctypes.c_ulong),
        ("dmDisplayFlags",ctypes.c_ulong),("dmDisplayFrequency",ctypes.c_ulong),
        ("dmICMMethod",ctypes.c_ulong),("dmICMIntent",ctypes.c_ulong),
        ("dmMediaType",ctypes.c_ulong),("dmDitherType",ctypes.c_ulong),
        ("dmReserved1",ctypes.c_ulong),("dmReserved2",ctypes.c_ulong),
        ("dmPanningWidth",ctypes.c_ulong),("dmPanningHeight",ctypes.c_ulong),
    ]

class DISPLAY_DEVICE(ctypes.Structure):
    _fields_=[
        ("cb",ctypes.c_ulong),("DeviceName",ctypes.c_wchar*32),
        ("DeviceString",ctypes.c_wchar*128),("StateFlags",ctypes.c_ulong),
        ("DeviceID",ctypes.c_wchar*128),("DeviceKey",ctypes.c_wchar*128),
    ]

# Fixed-width CCD/SetupAPI structures used only by the read-only safety query.
class _LUID(ctypes.Structure):
    _fields_ = [("LowPart", ctypes.c_uint32), ("HighPart", ctypes.c_int32)]

class _RATIONAL(ctypes.Structure):
    _fields_ = [("Numerator", ctypes.c_uint32), ("Denominator", ctypes.c_uint32)]

class _PATH_SOURCE(ctypes.Structure):
    _fields_ = [("adapterId", _LUID), ("id", ctypes.c_uint32),
                ("modeInfoIdx", ctypes.c_uint32), ("statusFlags", ctypes.c_uint32)]

class _PATH_TARGET(ctypes.Structure):
    _fields_ = [("adapterId", _LUID), ("id", ctypes.c_uint32),
                ("modeInfoIdx", ctypes.c_uint32), ("outputTechnology", ctypes.c_uint32),
                ("rotation", ctypes.c_uint32), ("scaling", ctypes.c_uint32),
                ("refreshRate", _RATIONAL), ("scanLineOrdering", ctypes.c_uint32),
                ("targetAvailable", ctypes.c_int32), ("statusFlags", ctypes.c_uint32)]

class _PATH_INFO(ctypes.Structure):
    _fields_ = [("sourceInfo", _PATH_SOURCE), ("targetInfo", _PATH_TARGET),
                ("flags", ctypes.c_uint32)]

class _SOURCE_MODE(ctypes.Structure):
    _fields_ = [("width", ctypes.c_uint32), ("height", ctypes.c_uint32),
                ("pixelFormat", ctypes.c_uint32), ("x", ctypes.c_int32), ("y", ctypes.c_int32)]

class _MODE_UNION(ctypes.Union):
    _fields_ = [("sourceMode", _SOURCE_MODE), ("storage", ctypes.c_uint64 * 6)]

class _MODE_INFO(ctypes.Structure):
    _anonymous_ = ("mode",)
    _fields_ = [("infoType", ctypes.c_uint32), ("id", ctypes.c_uint32),
                ("adapterId", _LUID), ("mode", _MODE_UNION)]

class _DEVICE_INFO_HEADER(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint32), ("size", ctypes.c_uint32),
                ("adapterId", _LUID), ("id", ctypes.c_uint32)]

class _TARGET_NAME(ctypes.Structure):
    _fields_ = [("header", _DEVICE_INFO_HEADER), ("flags", ctypes.c_uint32),
                ("outputTechnology", ctypes.c_uint32),
                ("edidManufactureId", ctypes.c_uint16), ("edidProductCodeId", ctypes.c_uint16),
                ("connectorInstance", ctypes.c_uint32),
                ("monitorFriendlyDeviceName", ctypes.c_wchar * 64),
                ("monitorDevicePath", ctypes.c_wchar * 128)]

class _GUID(ctypes.Structure):
    _fields_ = [("Data1", ctypes.c_uint32), ("Data2", ctypes.c_uint16),
                ("Data3", ctypes.c_uint16), ("Data4", ctypes.c_ubyte * 8)]

class _DEVICE_INTERFACE_DATA(ctypes.Structure):
    _fields_ = [("cbSize", ctypes.c_uint32), ("InterfaceClassGuid", _GUID),
                ("Flags", ctypes.c_uint32), ("Reserved", ctypes.c_size_t)]

class _DEVICE_INFO_DATA(ctypes.Structure):
    _fields_ = [("cbSize", ctypes.c_uint32), ("ClassGuid", _GUID),
                ("DevInst", ctypes.c_uint32), ("Reserved", ctypes.c_size_t)]

# ── Resolution Engine ──────────────────────────────────────────────────
class ResolutionEngine:
    @staticmethod
    def _monitor_instance_id(device_path):
        """Resolve a CCD monitor interface through SetupAPI, never its label/model."""
        setup = ctypes.WinDLL("setupapi", use_last_error=True)
        setup.SetupDiCreateDeviceInfoList.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        setup.SetupDiCreateDeviceInfoList.restype = ctypes.c_void_p
        setup.SetupDiOpenDeviceInterfaceW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p,
                                                     ctypes.c_uint32, ctypes.POINTER(_DEVICE_INTERFACE_DATA)]
        setup.SetupDiOpenDeviceInterfaceW.restype = ctypes.c_int32
        setup.SetupDiGetDeviceInterfaceDetailW.argtypes = [ctypes.c_void_p,
            ctypes.POINTER(_DEVICE_INTERFACE_DATA), ctypes.c_void_p, ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32), ctypes.POINTER(_DEVICE_INFO_DATA)]
        setup.SetupDiGetDeviceInterfaceDetailW.restype = ctypes.c_int32
        setup.SetupDiGetDeviceInstanceIdW.argtypes = [ctypes.c_void_p,
            ctypes.POINTER(_DEVICE_INFO_DATA), ctypes.c_wchar_p, ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32)]
        setup.SetupDiGetDeviceInstanceIdW.restype = ctypes.c_int32
        setup.SetupDiDestroyDeviceInfoList.argtypes = [ctypes.c_void_p]
        setup.SetupDiDestroyDeviceInfoList.restype = ctypes.c_int32
        handle = setup.SetupDiCreateDeviceInfoList(None, None)
        if handle in (None, ctypes.c_void_p(-1).value):
            raise OSError(ctypes.get_last_error(), "Could not open monitor device information")
        try:
            interface = _DEVICE_INTERFACE_DATA()
            interface.cbSize = ctypes.sizeof(interface)
            if not setup.SetupDiOpenDeviceInterfaceW(handle, device_path, 0, ctypes.byref(interface)):
                raise OSError(ctypes.get_last_error(), "Could not resolve active monitor interface")
            required = ctypes.c_uint32()
            setup.SetupDiGetDeviceInterfaceDetailW(handle, ctypes.byref(interface), None,
                                                   0, ctypes.byref(required), None)
            if required.value < 6 or required.value > 65536:
                raise OSError("Unknown active monitor interface details")
            detail = ctypes.create_string_buffer(required.value)
            # SP_DEVICE_INTERFACE_DETAIL_DATA_W has an architecture-specific cbSize.
            ctypes.cast(detail, ctypes.POINTER(ctypes.c_uint32))[0] = 8 if ctypes.sizeof(ctypes.c_void_p) == 8 else 6
            device = _DEVICE_INFO_DATA()
            device.cbSize = ctypes.sizeof(device)
            if not setup.SetupDiGetDeviceInterfaceDetailW(handle, ctypes.byref(interface), detail,
                    required.value, None, ctypes.byref(device)):
                raise OSError(ctypes.get_last_error(), "Could not read active monitor identity")
            instance_id = ctypes.create_unicode_buffer(512)
            if not setup.SetupDiGetDeviceInstanceIdW(handle, ctypes.byref(device), instance_id,
                                                      len(instance_id), None):
                raise OSError(ctypes.get_last_error(), "Could not read active monitor instance ID")
            if not instance_id.value:
                raise OSError("Active monitor instance ID is empty")
            return instance_id.value
        finally:
            setup.SetupDiDestroyDeviceInfoList(handle)

    @staticmethod
    def get_active_display_paths():
        """Return verified usable CCD paths and exact PnP IDs, or an explicit error.

        This is a read-only QueryDisplayConfig snapshot. A PnP device being
        enabled is deliberately insufficient evidence of a working display.
        """
        try:
            user32 = ctypes.WinDLL("user32", use_last_error=True)
            uint_ptr = ctypes.POINTER(ctypes.c_uint32)
            user32.GetDisplayConfigBufferSizes.argtypes = [ctypes.c_uint32, uint_ptr, uint_ptr]
            user32.GetDisplayConfigBufferSizes.restype = ctypes.c_int32
            user32.QueryDisplayConfig.argtypes = [ctypes.c_uint32, uint_ptr,
                ctypes.POINTER(_PATH_INFO), uint_ptr, ctypes.POINTER(_MODE_INFO), ctypes.c_void_p]
            user32.QueryDisplayConfig.restype = ctypes.c_int32
            user32.DisplayConfigGetDeviceInfo.argtypes = [ctypes.POINTER(_DEVICE_INFO_HEADER)]
            user32.DisplayConfigGetDeviceInfo.restype = ctypes.c_int32
            # A hotplug between the size query and snapshot can grow the arrays.
            for _ in range(3):
                path_count, mode_count = ctypes.c_uint32(), ctypes.c_uint32()
                code = user32.GetDisplayConfigBufferSizes(2, ctypes.byref(path_count), ctypes.byref(mode_count))
                if code:
                    return [], f"GetDisplayConfigBufferSizes failed (code {code})"
                if path_count.value > 10000 or mode_count.value > 20000:
                    return [], "Active display-path counts are invalid"
                paths = (_PATH_INFO * path_count.value)()
                modes = (_MODE_INFO * mode_count.value)()
                code = user32.QueryDisplayConfig(2, ctypes.byref(path_count), paths,
                                                 ctypes.byref(mode_count), modes, None)
                if code == 122:  # ERROR_INSUFFICIENT_BUFFER: retry the entire snapshot.
                    continue
                if code:
                    return [], f"QueryDisplayConfig failed (code {code})"
                result = []
                for entry in paths[:path_count.value]:
                    source = entry.sourceInfo
                    index = source.modeInfoIdx
                    if not (entry.flags & 1) or not entry.targetInfo.targetAvailable or index >= mode_count.value:
                        return [], "Active display-path usability is unknown"
                    mode = modes[index]
                    if (mode.infoType != 1 or mode.id != source.id or
                            mode.adapterId.LowPart != source.adapterId.LowPart or
                            mode.adapterId.HighPart != source.adapterId.HighPart or
                            not mode.sourceMode.width or not mode.sourceMode.height):
                        return [], "Active display source mode is unknown"
                    name = _TARGET_NAME()
                    name.header.type = 2  # DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME
                    name.header.size = ctypes.sizeof(name)
                    name.header.adapterId = entry.targetInfo.adapterId
                    name.header.id = entry.targetInfo.id
                    code = user32.DisplayConfigGetDeviceInfo(ctypes.byref(name.header))
                    if code or not name.monitorDevicePath:
                        return [], f"Active monitor identity query failed (code {code})"
                    result.append({"instance_id": ResolutionEngine._monitor_instance_id(name.monitorDevicePath),
                                   "width": mode.sourceMode.width, "height": mode.sourceMode.height})
                return result, None
            return [], "Active display paths kept changing; refresh and try again"
        except Exception as exc:
            return [], f"Active display-path enumeration failed: {exc}"

    @staticmethod
    def get_displays():
        displays=[]; i=0
        while True:
            dd=DISPLAY_DEVICE(); dd.cb=ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None,i,ctypes.byref(dd),0): break
            if dd.StateFlags & DD_ACTIVE:
                displays.append({
                    # `name` is the live ChangeDisplaySettingsEx target.  Keep
                    # it alongside the human label so duplicate GPU names can
                    # never select the first matching adapter by accident.
                    "name":dd.DeviceName,"target_id":dd.DeviceName,
                    "adapter_id":dd.DeviceID.strip(),
                    "display_path":dd.DeviceID.strip(),
                    "string":dd.DeviceString.strip(),
                    "primary":bool(dd.StateFlags & DD_PRIMARY),
                    "connection_state":"active"
                })
            i+=1
        return displays

    @staticmethod
    def get_display_monitors():
        """Get active displays enriched with connected monitor hardware IDs."""
        displays = []; i = 0
        while True:
            dd = DISPLAY_DEVICE(); dd.cb = ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0): break
            if dd.StateFlags & DD_ACTIVE:
                # Query monitor attached to this adapter
                mon = DISPLAY_DEVICE(); mon.cb = ctypes.sizeof(DISPLAY_DEVICE)
                mon_hw = ""
                mon_name = ""
                if ctypes.windll.user32.EnumDisplayDevicesW(dd.DeviceName, 0, ctypes.byref(mon), 0):
                    # mon.DeviceID looks like: MONITOR\\SAM7200\\{guid}
                    parts = mon.DeviceID.split("\\")
                    mon_hw = parts[1] if len(parts) >= 2 else ""
                    mon_name = mon.DeviceString.strip()
                displays.append({
                    "name": dd.DeviceName,
                    "target_id": dd.DeviceName,
                    "adapter_id": dd.DeviceID.strip(),
                    "display_path": dd.DeviceID.strip(),
                    "string": dd.DeviceString.strip(),
                    "primary": bool(dd.StateFlags & DD_PRIMARY),
                    "monitor_hw": mon_hw,
                    "monitor_name": mon_name,
                })
            i += 1
        return displays


    @staticmethod
    def get_current(device_name=None):
        dm=DEVMODE(); dm.dmSize=ctypes.sizeof(DEVMODE)
        if ctypes.windll.user32.EnumDisplaySettingsW(device_name,ENUM_CURRENT,ctypes.byref(dm)):
            return {"width":dm.dmPelsWidth,"height":dm.dmPelsHeight,
                    "frequency":dm.dmDisplayFrequency,"bpp":dm.dmBitsPerPel}
        return None

    @staticmethod
    def get_modes(device_name=None):
        modes=[]; seen=set(); i=0
        while True:
            dm=DEVMODE(); dm.dmSize=ctypes.sizeof(DEVMODE)
            if not ctypes.windll.user32.EnumDisplaySettingsW(device_name,i,ctypes.byref(dm)): break
            k=(dm.dmPelsWidth,dm.dmPelsHeight,dm.dmDisplayFrequency,dm.dmBitsPerPel)
            if k not in seen and dm.dmPelsWidth>0:
                seen.add(k)
                modes.append({"width":dm.dmPelsWidth,"height":dm.dmPelsHeight,
                               "frequency":dm.dmDisplayFrequency,"bpp":dm.dmBitsPerPel})
            i+=1
        modes.sort(key=lambda m:(-m["width"],-m["height"],-m["frequency"]))
        return modes

    @staticmethod
    def apply_mode(device_name,width,height,frequency,bpp=32):
        dm=DEVMODE(); dm.dmSize=ctypes.sizeof(DEVMODE)
        dm.dmPelsWidth=width; dm.dmPelsHeight=height
        dm.dmDisplayFrequency=frequency; dm.dmBitsPerPel=bpp
        dm.dmFields=DM_PELSWIDTH|DM_PELSHEIGHT|DM_FREQ|DM_BITSPERPEL
        r=ctypes.windll.user32.ChangeDisplaySettingsExW(device_name,ctypes.byref(dm),None,CDS_TEST,None)
        if r!=DISP_CHANGE_SUCCESSFUL: return False,f"Mode not supported (code {r})"
        r=ctypes.windll.user32.ChangeDisplaySettingsExW(device_name,ctypes.byref(dm),None,CDS_UPDATEREGISTRY,None)
        if r==DISP_CHANGE_SUCCESSFUL: return True,f"Applied {width}x{height} @ {frequency}Hz"
        if r==DISP_CHANGE_RESTART: return True,"Applied — restart required to take effect"
        return False,f"Failed to apply (code {r})"

    @staticmethod
    def set_primary(device_name):
        displays = []
        i = 0
        while True:
            dd = DISPLAY_DEVICE(); dd.cb = ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0): break
            if dd.StateFlags & DD_ACTIVE:
                dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
                if ctypes.windll.user32.EnumDisplaySettingsW(dd.DeviceName, ENUM_CURRENT, ctypes.byref(dm)):
                    displays.append({"name": dd.DeviceName, "dm": dm, "primary": bool(dd.StateFlags & DD_PRIMARY)})
            i += 1

        target = next((d for d in displays if d["name"] == device_name), None)
        if not target: return False, "Monitor not found or inactive"

        offsetX = -target["dm"].dmPositionX
        offsetY = -target["dm"].dmPositionY
        if offsetX == 0 and offsetY == 0: return True, "Already primary"

        flags = CDS_UPDATEREGISTRY | 0x10000000 # CDS_NORESET
        staged = []
        for d in displays:
            d["dm"].dmPositionX += offsetX
            d["dm"].dmPositionY += offsetY
            d["dm"].dmFields = 0x20 # DM_POSITION
            # Add CDS_SET_PRIMARY to target
            f = flags | 0x10 if d["name"] == device_name else flags
            result = ctypes.windll.user32.ChangeDisplaySettingsExW(d["name"], ctypes.byref(d["dm"]), None, f, None)
            if result not in (DISP_CHANGE_SUCCESSFUL, DISP_CHANGE_RESTART):
                # Commit nothing when a staging call fails; report the exact
                # adapter so callers can show a partial/failed outcome.
                ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
                return False, f"Failed to stage {d['name']} (code {result})"
            staged.append(d["name"])

        r = ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
        if r == DISP_CHANGE_SUCCESSFUL: return True, "Set as main display"
        return False, f"Failed to set primary (code {r})"

    @staticmethod
    def get_all_displays():
        """Get ALL display devices including disconnected (software-detached) ones."""
        displays = []; i = 0
        while True:
            dd = DISPLAY_DEVICE(); dd.cb = ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0): break
            # Include active and also attached-but-inactive displays
            # Skip devices with no DeviceString (phantom entries)
            if dd.DeviceString.strip():
                active = bool(dd.StateFlags & DD_ACTIVE)
                primary = bool(dd.StateFlags & DD_PRIMARY)
                # Get monitor name
                mon = DISPLAY_DEVICE(); mon.cb = ctypes.sizeof(DISPLAY_DEVICE)
                mon_name = ""
                mon_hw = ""
                if ctypes.windll.user32.EnumDisplayDevicesW(dd.DeviceName, 0, ctypes.byref(mon), 0):
                    mon_name = mon.DeviceString.strip()
                    parts = mon.DeviceID.split("\\")
                    mon_hw = parts[1] if len(parts) >= 2 else ""
                displays.append({
                    "name": dd.DeviceName,        # \\.\DISPLAY1
                    "string": dd.DeviceString.strip(),  # Intel(R) UHD Graphics
                    "primary": primary,
                    "active": active,
                    "monitor_name": mon_name,
                    "monitor_hw": mon_hw,
                    "connection_state": "active" if active else "software_disconnected",
                })
            i += 1
        return displays

    @staticmethod
    def get_layout():
        """Capture the current position/mode of ALL active displays.
        Returns {device_name: {x, y, width, height, freq}}"""
        layout = {}; i = 0
        while True:
            dd = DISPLAY_DEVICE(); dd.cb = ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0): break
            if dd.StateFlags & DD_ACTIVE:
                dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
                if ctypes.windll.user32.EnumDisplaySettingsW(dd.DeviceName, ENUM_CURRENT, ctypes.byref(dm)):
                    layout[dd.DeviceName] = {
                        "x": dm.dmPositionX, "y": dm.dmPositionY,
                        "width": dm.dmPelsWidth, "height": dm.dmPelsHeight,
                        "freq": dm.dmDisplayFrequency,
                    }
            i += 1
        return layout

    @staticmethod
    def disconnect_display(device_name):
        """Software-disconnect a display (like 'Disconnect this display' in Settings)."""
        active = ResolutionEngine.get_displays()
        if len(active) <= 1:
            return False, "Refused: cannot disconnect the last usable display"
        if not any(d.get("name") == device_name for d in active):
            return False, "Display target disappeared; refresh and try again"
        dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
        dm.dmPelsWidth = 0
        dm.dmPelsHeight = 0
        dm.dmPositionX = 0
        dm.dmPositionY = 0
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_POSITION
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(
            device_name, ctypes.byref(dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None)
        if r != DISP_CHANGE_SUCCESSFUL:
            return False, f"Failed to disconnect (code {r})"
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
        if r == DISP_CHANGE_SUCCESSFUL:
            return True, f"Disconnected {device_name}"
        return False, f"Failed to apply (code {r})"

    @staticmethod
    def connect_extend(device_name, saved_layout=None):
        """Re-attach a disconnected display. Uses saved_layout position if available."""
        # Check if we have a saved position for this display
        if saved_layout and device_name in saved_layout:
            sv = saved_layout[device_name]
            dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
            # Get preferred mode first (for resolution/freq)
            if not ctypes.windll.user32.EnumDisplaySettingsW(device_name, 0, ctypes.byref(dm)):
                return False, "Could not get display mode"
            # Override with saved position and resolution
            dm.dmPositionX = sv["x"]
            dm.dmPositionY = sv["y"]
            dm.dmPelsWidth = sv["width"]
            dm.dmPelsHeight = sv["height"]
            dm.dmDisplayFrequency = sv["freq"]
            dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_FREQ
            r = ctypes.windll.user32.ChangeDisplaySettingsExW(
                device_name, ctypes.byref(dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None)
            if r != DISP_CHANGE_SUCCESSFUL:
                return False, f"Failed to restore (code {r})"
            r = ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
            if r == DISP_CHANGE_SUCCESSFUL:
                return True, f"Restored {device_name} to saved position"
            return False, f"Failed to apply (code {r})"

        # No saved layout — place at rightmost edge
        right_edge = 0; i = 0
        while True:
            dd = DISPLAY_DEVICE(); dd.cb = ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0): break
            if dd.StateFlags & DD_ACTIVE and dd.DeviceName != device_name:
                dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
                if ctypes.windll.user32.EnumDisplaySettingsW(dd.DeviceName, ENUM_CURRENT, ctypes.byref(dm)):
                    edge = dm.dmPositionX + dm.dmPelsWidth
                    if edge > right_edge: right_edge = edge
            i += 1

        dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
        if not ctypes.windll.user32.EnumDisplaySettingsW(device_name, 0, ctypes.byref(dm)):
            return False, "Could not get display mode"
        dm.dmPositionX = right_edge
        dm.dmPositionY = 0
        dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_FREQ
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(
            device_name, ctypes.byref(dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None)
        if r != DISP_CHANGE_SUCCESSFUL:
            return False, f"Failed to extend (code {r})"
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
        if r == DISP_CHANGE_SUCCESSFUL:
            return True, f"Extended {device_name}"
        return False, f"Failed to apply (code {r})"

    @staticmethod
    def duplicate_display(device_name, target_name):
        """Duplicate device_name onto the same position as target_name."""
        if device_name == target_name:
            return False, "Source and target must be different displays"
        active = {d.get("name") for d in ResolutionEngine.get_displays()}
        if device_name not in active or target_name not in active:
            return False, "Source or target display disappeared; refresh and try again"
        # Get target's current position
        tdm = DEVMODE(); tdm.dmSize = ctypes.sizeof(DEVMODE)
        if not ctypes.windll.user32.EnumDisplaySettingsW(target_name, ENUM_CURRENT, ctypes.byref(tdm)):
            return False, "Could not get target display settings"

        dm = DEVMODE(); dm.dmSize = ctypes.sizeof(DEVMODE)
        # Try to get current mode, fall back to mode 0
        if not ctypes.windll.user32.EnumDisplaySettingsW(device_name, ENUM_CURRENT, ctypes.byref(dm)):
            if not ctypes.windll.user32.EnumDisplaySettingsW(device_name, 0, ctypes.byref(dm)):
                return False, "Could not get display mode"

        dm.dmPositionX = tdm.dmPositionX
        dm.dmPositionY = tdm.dmPositionY
        dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_FREQ
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(
            device_name, ctypes.byref(dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None)
        if r != DISP_CHANGE_SUCCESSFUL:
            return False, f"Failed to duplicate (code {r})"
        r = ctypes.windll.user32.ChangeDisplaySettingsExW(None, None, None, 0, None)
        if r == DISP_CHANGE_SUCCESSFUL:
            return True, f"Duplicated onto {target_name}"
        return False, f"Failed to apply (code {r})"

# ── Monitor Engine ─────────────────────────────────────────────────────

class MonitorEngine:
    @staticmethod
    def _ps(cmd, timeout=15):
        """Run a PowerShell command silently (no visible window)."""
        try:
            r = subprocess.run(
                ["powershell", "-NoProfile", "-NonInteractive",
                 "-WindowStyle", "Hidden", "-Command", cmd],
                capture_output=True, text=True, timeout=timeout,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            return r.stdout.strip(), r.stderr.strip(), r.returncode
        except Exception as e:
            return "", str(e), -1

    @classmethod
    def get_monitors(cls):
        cmd = (
            "Get-PnpDevice -Class Monitor | "
            "Select-Object FriendlyName,InstanceId,Status,Present,ConfigManagerErrorCode | "
            "ConvertTo-Json -Depth 3"
        )
        out, err, code = cls._ps(cmd)
        if code != 0:
            return [], err or f"Monitor enumeration failed (code {code})"
        if not out:
            return [], err or "No output"
        try:
            data = json.loads(out)
            if isinstance(data, dict):
                data = [data]
            result = []
            for d in data:
                iid = d.get("InstanceId", "")
                if "DEFAULT_MONITOR" in iid:
                    continue
                err_code = d.get("ConfigManagerErrorCode", -1)
                present = d.get("Present")
                # Missing/problem states must not masquerade as a known usable
                # device when the destructive-operation guard reads this data.
                if not isinstance(err_code, int) or isinstance(err_code, bool):
                    err_code = -1
                enabled = True if err_code == 0 else False if err_code == 22 else None
                present = present if isinstance(present, bool) else None
                state = "unknown" if enabled is None else "enabled" if enabled else "disabled"
                if present is False:
                    state = "non_present"
                candidate = {
                    "name":        d.get("FriendlyName") or "Unknown Monitor",
                    "instance_id": iid,
                    "status":      d.get("Status", "Unknown"),
                    "present":     present,
                    "connection_state": state,
                    "enabled":     enabled,
                }
                # Do not group by hardware model: two identical panels have
                # different InstanceIds and must remain separate targets.
                # Build in input order while retaining every unique instance.
                if not any(m["instance_id"] == iid for m in result):
                    result.append(candidate)
            return result, None
        except Exception as e:
            return [], str(e)

    @classmethod
    def set_state(cls, instance_id, enable):
        """Toggle a single monitor — wraps set_batch for convenience."""
        results = cls.set_batch({instance_id: "enable" if enable else "disable"})
        ok, msg = results.get(instance_id, (False, "Unknown error"))
        return ok, msg

    @classmethod
    def set_batch(cls, actions_dict):
        """
        Enable replacements, verify active paths, then safely disable targets.
        actions_dict: {instance_id: 'enable' | 'disable'}
        Returns:      {instance_id: (success: bool, message: str)}
        """
        if not actions_dict:
            return {}
        if (any(not isinstance(iid, str) or not iid or action not in ("enable", "disable")
                for iid, action in actions_dict.items()) or
                len({iid.casefold() for iid in actions_dict}) != len(actions_dict)):
            return {iid: (False, "Refused: invalid or ambiguous monitor action") for iid in actions_dict}
        enables = {iid: action for iid, action in actions_dict.items() if action == "enable"}
        disables = {iid: action for iid, action in actions_dict.items() if action == "disable"}
        disable_ids = {iid.casefold() for iid in disables}
        if disables:
            active, known, error = cls._usable_display_ids()
            if not error and any(iid.casefold() not in known for iid in actions_dict):
                error = "Requested monitor identity is missing from the current inventory"
            if not error and not (active - disable_ids) and not enables:
                error = "Operation would disable the last usable display"
            if error:
                return {iid: (False, f"Refused: {error}") for iid in actions_dict}

        results = cls._run_state_actions(enables) if enables else {}
        if not disables:
            return results
        if any(not results[iid][0] for iid in enables):
            results.update({iid: (False, "Refused: replacement Enable failed; no Disable dispatched")
                            for iid in disables})
            return results
        # Re-read BOTH inventories after Enable, and again before each Disable.
        # An enabled PnP entry without a positive-size active CCD path does not
        # count as a replacement, even when its command returned success.
        for iid in disables:
            active, known, error = cls._usable_display_ids()
            missing_replacements = [target for target in enables if target.casefold() not in active]
            if not error and missing_replacements:
                error = "Replacement Enable succeeded, but no usable active display path was verified"
            if not error and iid.casefold() not in known:
                error = "Requested monitor disappeared from the current inventory"
            if not error and not (active - disable_ids):
                error = "Operation would disable the last usable display"
            if error:
                for target in disables:
                    results.setdefault(target, (False, f"Refused: {error}"))
                return results
            result = cls._run_state_actions({iid: "disable"})
            results.update(result)
            if not result[iid][0]:
                for target in disables:
                    results.setdefault(target, (False, "Refused: previous Disable failed; batch stopped"))
                return results
        return results

    @classmethod
    def _usable_display_ids(cls):
        """Fail closed when either inventory cannot establish usable identities."""
        try:
            monitors, error = cls.get_monitors()
            if error:
                return set(), set(), f"Monitor enumeration failed: {error}"
            known = {}
            for monitor in monitors:
                iid = monitor.get("instance_id")
                if not isinstance(iid, str) or not iid or iid.casefold() in known:
                    return set(), set(), "Monitor inventory has unknown or ambiguous identities"
                if (not isinstance(monitor.get("present"), bool) or
                        (monitor["present"] and not isinstance(monitor.get("enabled"), bool))):
                    return set(), set(), "Monitor presence or enabled state is unknown"
                known[iid.casefold()] = monitor
            paths, error = ResolutionEngine.get_active_display_paths()
            if error:
                return set(), set(known), error
            active = set()
            for path in paths:
                iid = path.get("instance_id", "").casefold()
                monitor = known.get(iid)
                if (not monitor or monitor.get("present") is not True or
                        monitor.get("enabled") is not True or
                        path.get("width", 0) <= 0 or path.get("height", 0) <= 0):
                    return set(), set(known), "Active display-path usability or identity is unknown"
                active.add(iid)
            if not active:
                return set(), set(known), "No usable active display path was verified"
            return active, set(known), None
        except Exception as exc:
            return set(), set(), f"Display-state verification failed: {exc}"

    @classmethod
    def _run_state_actions(cls, actions_dict):
        """Dispatch one phase and require explicit success plus a zero exit code."""
        lines = []
        for iid, action in actions_dict.items():
            verb    = "Enable" if action == "enable" else "Disable"
            safe    = iid.replace("'", "''")
            lines.append(
                f"try {{ {verb}-PnpDevice -InstanceId '{safe}' -Confirm:$false "
                f"-ErrorAction Stop; Write-Output 'OK|{safe}' }} "
                f"catch {{ Write-Output ('ERR|{safe}|' + $_.Exception.Message) }}"
            )
        script = "; ".join(lines)
        out, err, code = cls._ps(script)
        if code != 0:
            return {iid: (False, err or f"Monitor operation failed (code {code})") for iid in actions_dict}
        results = {}
        requested = {iid.casefold(): iid for iid in actions_dict}
        for line in (out or "").splitlines():
            line = line.strip()
            if line.startswith("OK|"):
                found_iid = requested.get(line[3:].casefold())
                if found_iid:
                    results[found_iid] = (True, "OK")
            elif line.startswith("ERR|"):
                parts = line.split("|", 2)
                found_iid = requested.get(parts[1].casefold()) if len(parts) > 1 else None
                emsg      = parts[2] if len(parts) > 2 else "Failed"
                if found_iid:
                    results[found_iid] = (False, emsg)
        # Fill in any that got no output (shouldn't happen, but be safe)
        for iid in actions_dict:
            if iid not in results:
                results[iid] = (False, err or "No output")
        return results

    @classmethod
    def set_all(cls, enable, monitors):
        """Enable monitors or pass a disable batch through the safety guard."""
        actions = {m["instance_id"]: ("enable" if enable else "disable") for m in monitors}
        batch   = cls.set_batch(actions)
        return [(m["name"], *batch.get(m["instance_id"], (False, "No result")))
                for m in monitors]

    @classmethod
    def remove_device(cls, instance_id):
        """Uninstall a ghost/phantom monitor from Device Manager."""
        safe = instance_id.replace('`', '``').replace('"', '`"')
        cmd = (
            f'try {{ $dev = Get-PnpDevice -InstanceId "{safe}" -ErrorAction Stop; '
            f'if ($dev.Present -eq $true) {{ throw "Device is present; ghost cleanup is only for non-present devices" }}; '
            f'& pnputil /remove-device "{safe}" | Out-Null; '
            f'if ($LASTEXITCODE -ne 0) {{ throw "pnputil failed with exit code $LASTEXITCODE" }}; '
            f'$remaining = Get-PnpDevice -InstanceId "{safe}" -ErrorAction SilentlyContinue; '
            f'if ($remaining) {{ throw "Device removal was not verified" }}; '
            f'Write-Output "OK" }} '
            f'catch {{ Write-Output "ERR|$($_.Exception.Message)" }}'
        )
        out, err, code = cls._ps(cmd, timeout=20)
        if out.startswith("OK"):
            return True, "Device removed"
        elif out.startswith("ERR|"):
            return False, out[4:]
        return False, err or "Failed to remove device"

# ── Profile Engine ─────────────────────────────────────────────────────
def _data_path(f):
    base=os.path.dirname(sys.executable) if getattr(sys,"frozen",False) else os.path.dirname(os.path.abspath(__file__))
    return os.path.join(base,f)

class ProfileEngine:
    FILE=_data_path("display_profiles.json")
    last_error = None

    @classmethod
    def load(cls):
        cls.last_error = None
        try:
            with open(cls.FILE,"r",encoding="utf-8") as f:
                profiles = json.load(f)
            if not isinstance(profiles, list):
                raise ValueError("profile file must contain a JSON array")
            normalized = []
            for profile in profiles:
                if not isinstance(profile, dict):
                    raise ValueError("profile entries must be JSON objects")
                profile = dict(profile)
                actions = profile.get("monitor_actions")
                if not isinstance(actions, dict):
                    actions = {}
                else:
                    actions = dict(actions)
                # Legacy profiles only carried disable_monitors. Import them
                # in memory and retain the original field for compatibility.
                for iid in profile.get("disable_monitors", []) or []:
                    actions.setdefault(iid, "disable")
                profile["monitor_actions"] = actions
                normalized.append(profile)
            return normalized
        except FileNotFoundError:
            return []
        except (OSError, ValueError, json.JSONDecodeError) as exc:
            cls.last_error = f"Could not read {cls.FILE}: {exc}"
            return []

    @classmethod
    def save(cls,profiles):
        parent = os.path.dirname(cls.FILE) or "."
        if os.path.exists(cls.FILE):
            backup = cls.FILE + ".migration-backup"
            if not os.path.exists(backup):
                shutil.copy2(cls.FILE, backup)
        fd, tmp = tempfile.mkstemp(prefix="display_profiles.", suffix=".tmp", dir=parent)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(profiles, f, indent=2)
                f.flush(); os.fsync(f.fileno())
            os.replace(tmp, cls.FILE)
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)

    @classmethod
    def add(cls, name, monitor_name, monitor_device, width, height, freq, bpp=32,
            disable_monitors=None, monitor_actions=None, monitor_adapter_id=""):
        p = cls.load()
        if cls.last_error:
            raise ValueError(cls.last_error)
        profile = {
            "id": f"p_{int(datetime.now().timestamp()*1000)}",
            "name": name, "monitor_name": monitor_name, "monitor_device": monitor_device,
            "monitor_adapter_id": monitor_adapter_id or "",
            "width": int(width), "height": int(height), "frequency": int(freq), "bpp": int(bpp),
            "disable_monitors": disable_monitors or [],
            "monitor_actions": dict(monitor_actions or {}),
            "created": datetime.now().strftime("%Y-%m-%d %H:%M")
        }
        p.append(profile); cls.save(p); return profile

    @classmethod
    def edit(cls,pid,**kw):
        p=cls.load()
        if cls.last_error:
            raise ValueError(cls.last_error)
        for x in p:
            if x["id"]==pid: x.update(kw); x["updated"]=datetime.now().strftime("%Y-%m-%d %H:%M")
        cls.save(p); return p

    @classmethod
    def delete(cls,pid):
        p=cls.load()
        if cls.last_error:
            raise ValueError(cls.last_error)
        p=[x for x in p if x["id"]!=pid]; cls.save(p); return p

    @classmethod
    def apply(cls, profile):
        """Apply resolution then run monitor actions (enable/disable) from the profile."""
        saved_target = profile.get("monitor_device")
        if not saved_target:
            return False, "Profile has no explicit display target"
        live = ResolutionEngine.get_displays()
        matches = [d for d in live if (d.get("target_id") or d.get("name")) == saved_target]
        saved_adapter = profile.get("monitor_adapter_id")
        if saved_adapter:
            matches = [d for d in matches if d.get("adapter_id") == saved_adapter]
        if len(matches) != 1:
            return False, "Saved display target is missing or ambiguous; edit the profile and choose a display"
        device = matches[0].get("target_id") or matches[0].get("name")
        ok, msg = ResolutionEngine.apply_mode(
            device, profile["width"], profile["height"],
            profile["frequency"], profile.get("bpp", 32))

        # New-style: monitor_actions dict {iid: 'enable'|'disable'}
        actions = dict(profile.get("monitor_actions", {}) or {})
        # Backward compat: old-style disable_monitors list
        if not actions:
            for iid in profile.get("disable_monitors", []):
                actions.setdefault(iid, "disable")

        if actions and ok:
            # Filter: only act when desired state differs from current state
            monitors, _ = MonitorEngine.get_monitors()
            current_state = {m["instance_id"]: m["enabled"] for m in monitors}
            filtered = {
                iid: act for iid, act in actions.items()
                if current_state.get(iid, None) != (act == "enable")
            }
            if filtered:
                batch    = MonitorEngine.set_batch(filtered)
                en_ok    = sum(1 for iid, act in filtered.items() if act=="enable"  and batch.get(iid,(False,))[0])
                dis_ok   = sum(1 for iid, act in filtered.items() if act=="disable" and batch.get(iid,(False,))[0])
                en_fail  = sum(1 for iid, act in filtered.items() if act=="enable"  and not batch.get(iid,(False,))[0])
                dis_fail = sum(1 for iid, act in filtered.items() if act=="disable" and not batch.get(iid,(False,))[0])
                parts = []
                if en_ok:              parts.append(f"Enabled {en_ok}")
                if dis_ok:             parts.append(f"Disabled {dis_ok}")
                if en_fail or dis_fail:parts.append(f"{en_fail+dis_fail} failed (need admin)")
                if parts:              msg += " | " + ", ".join(parts) + " monitor(s)"
                if en_fail or dis_fail:
                    ok = False
        return ok, msg
