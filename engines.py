import ctypes, subprocess, json, os, sys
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

# ── Resolution Engine ──────────────────────────────────────────────────
class ResolutionEngine:
    @staticmethod
    def get_displays():
        displays=[]; i=0
        while True:
            dd=DISPLAY_DEVICE(); dd.cb=ctypes.sizeof(DISPLAY_DEVICE)
            if not ctypes.windll.user32.EnumDisplayDevicesW(None,i,ctypes.byref(dd),0): break
            if dd.StateFlags & DD_ACTIVE:
                displays.append({
                    "name":dd.DeviceName,"string":dd.DeviceString.strip(),
                    "primary":bool(dd.StateFlags & DD_PRIMARY)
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
        for d in displays:
            d["dm"].dmPositionX += offsetX
            d["dm"].dmPositionY += offsetY
            d["dm"].dmFields = 0x20 # DM_POSITION
            # Add CDS_SET_PRIMARY to target
            f = flags | 0x10 if d["name"] == device_name else flags
            ctypes.windll.user32.ChangeDisplaySettingsExW(d["name"], ctypes.byref(d["dm"]), None, f, None)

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
            "Select-Object FriendlyName,InstanceId,Status,ConfigManagerErrorCode | "
            "ConvertTo-Json -Depth 3"
        )
        out, err, code = cls._ps(cmd)
        if not out:
            return [], err or "No output"
        try:
            data = json.loads(out)
            if isinstance(data, dict):
                data = [data]
            seen_hw = {}
            for d in data:
                iid = d.get("InstanceId", "")
                if "DEFAULT_MONITOR" in iid:
                    continue
                parts = iid.split("\\")
                hw_id = "\\".join(parts[:2]) if len(parts) >= 2 else iid
                uid_str = parts[-1] if parts else ""
                try:
                    uid = int(uid_str.split("UID")[-1]) if "UID" in uid_str else 0
                except (ValueError, IndexError):
                    uid = 0
                err_code = d.get("ConfigManagerErrorCode", -1)
                candidate = {
                    "name":        d.get("FriendlyName") or "Unknown Monitor",
                    "instance_id": iid,
                    "status":      d.get("Status", "Unknown"),
                    "enabled":     err_code != 22,
                    "_uid":        uid,
                    "_hw":         hw_id,
                }
                if hw_id not in seen_hw or uid > seen_hw[hw_id]["_uid"]:
                    seen_hw[hw_id] = candidate
            result = [{k: v for k, v in m.items() if not k.startswith("_")}
                      for m in seen_hw.values()]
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
        Run multiple enable/disable operations in ONE PowerShell call.
        actions_dict: {instance_id: 'enable' | 'disable'}
        Returns:      {instance_id: (success: bool, message: str)}
        """
        if not actions_dict:
            return {}
        lines = []
        for iid, action in actions_dict.items():
            verb    = "Enable" if action == "enable" else "Disable"
            safe    = iid.replace("`", "``").replace('"', '`"')
            lines.append(
                f'try {{ {verb}-PnpDevice -InstanceId "{safe}" -Confirm:$false '
                f'-ErrorAction Stop; Write-Output "OK|{safe}" }} '
                f'catch {{ Write-Output "ERR|{safe}|$($_.Exception.Message)" }}'
            )
        script = "; ".join(lines)
        out, err, code = cls._ps(script)
        results = {}
        for line in (out or "").splitlines():
            line = line.strip()
            if line.startswith("OK|"):
                found_iid = line[3:]
                results[found_iid] = (True, "OK")
            elif line.startswith("ERR|"):
                parts = line.split("|", 2)
                found_iid = parts[1] if len(parts) > 1 else ""
                emsg      = parts[2] if len(parts) > 2 else "Failed"
                results[found_iid] = (False, emsg)
        # Fill in any that got no output (shouldn't happen, but be safe)
        for iid in actions_dict:
            if iid not in results:
                results[iid] = (False, err or "No output")
        return results

    @classmethod
    def set_all(cls, enable, monitors):
        """Enable or disable all monitors in one PowerShell call."""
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
            f'& pnputil /remove-device "{safe}" | Out-Null; '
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

    @classmethod
    def load(cls):
        try:
            with open(cls.FILE,"r",encoding="utf-8") as f: return json.load(f)
        except: return []

    @classmethod
    def save(cls,profiles):
        with open(cls.FILE,"w",encoding="utf-8") as f: json.dump(profiles,f,indent=2)

    @classmethod
    def add(cls, name, monitor_name, monitor_device, width, height, freq, bpp=32, disable_monitors=None):
        p = cls.load()
        profile = {
            "id": f"p_{int(datetime.now().timestamp()*1000)}",
            "name": name, "monitor_name": monitor_name, "monitor_device": monitor_device,
            "width": int(width), "height": int(height), "frequency": int(freq), "bpp": int(bpp),
            "disable_monitors": disable_monitors or [],
            "created": datetime.now().strftime("%Y-%m-%d %H:%M")
        }
        p.append(profile); cls.save(p); return profile

    @classmethod
    def edit(cls,pid,**kw):
        p=cls.load()
        for x in p:
            if x["id"]==pid: x.update(kw); x["updated"]=datetime.now().strftime("%Y-%m-%d %H:%M")
        cls.save(p); return p

    @classmethod
    def delete(cls,pid):
        p=[x for x in cls.load() if x["id"]!=pid]; cls.save(p); return p

    @classmethod
    def apply(cls, profile):
        """Apply resolution then run monitor actions (enable/disable) from the profile."""
        ok, msg = ResolutionEngine.apply_mode(
            profile["monitor_device"], profile["width"], profile["height"],
            profile["frequency"], profile.get("bpp", 32))

        # New-style: monitor_actions dict {iid: 'enable'|'disable'}
        actions = profile.get("monitor_actions", {})
        # Backward compat: old-style disable_monitors list
        if not actions:
            for iid in profile.get("disable_monitors", []):
                actions[iid] = "disable"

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
        return ok, msg
