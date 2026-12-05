import ctypes
import json
import unittest
from unittest.mock import MagicMock, patch

from engines import MonitorEngine, ResolutionEngine, _TARGET_NAME


A = r"DISPLAY\PANEL_A\INSTANCE_A"
B = r"DISPLAY\PANEL_B\INSTANCE_B"
C = r"DISPLAY\PANEL_C\INSTANCE_C"


def monitor(instance_id, enabled=True, present=True):
    return {"instance_id": instance_id, "enabled": enabled, "present": present}


def path(instance_id):
    return {"instance_id": instance_id, "width": 1920, "height": 1080}


class MonitorBatchSafetyTests(unittest.TestCase):
    def assert_no_disable(self, command):
        for call in command.call_args_list:
            self.assertNotIn("Disable-PnpDevice", call.args[0])

    def test_enumeration_failure_dispatches_no_disable(self):
        with patch.object(MonitorEngine, "get_monitors", return_value=([], "enumeration failed")), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{A}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable"})
        self.assertFalse(results[A][0])
        command.assert_not_called()
        self.assert_no_disable(command)

    def test_unknown_monitor_presence_dispatches_no_disable(self):
        inventory = [monitor(A), monitor(B, present=None)]
        with patch.object(MonitorEngine, "get_monitors", return_value=(inventory, None)), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             return_value=([path(A), path(B)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{A}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable"})
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_active_path_enumeration_failure_dispatches_no_disable(self):
        with patch.object(MonitorEngine, "get_monitors", return_value=([monitor(A), monitor(B)], None)), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             return_value=([], "QueryDisplayConfig failed")), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{A}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable"})
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_replacement_enable_failure_dispatches_no_disable(self):
        inventory = [monitor(A), monitor(B, enabled=False)]
        with patch.object(MonitorEngine, "get_monitors", return_value=(inventory, None)), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             return_value=([path(A)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"ERR|{B}|Access denied", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable", B: "enable"})
        self.assertFalse(results[B][0])
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_nonzero_enable_exit_with_ok_output_dispatches_no_disable(self):
        inventory = [monitor(A), monitor(B, enabled=False)]
        with patch.object(MonitorEngine, "get_monitors", return_value=(inventory, None)), \
                patch.object(ResolutionEngine, "get_active_display_paths",
                             return_value=([path(A)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{B}", "process failed", 1)) as command:
            results = MonitorEngine.set_batch({A: "disable", B: "enable"})
        self.assertFalse(results[B][0])
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_pnp_enable_success_without_active_replacement_dispatches_no_disable(self):
        inventories = [([monitor(A), monitor(B, enabled=False)], None),
                       ([monitor(A), monitor(B)], None)]
        with patch.object(MonitorEngine, "get_monitors", side_effect=inventories), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             return_value=([path(A)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{B}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable", B: "enable"})
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_enabled_pnp_device_without_active_path_does_not_save_last_display(self):
        with patch.object(MonitorEngine, "get_monitors", return_value=([monitor(A), monitor(B)], None)), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             return_value=([path(A)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{A}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable"})
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)

    def test_replacement_is_verified_active_between_enable_and_disable(self):
        events = []
        enabled = False

        def inventory():
            return [monitor(A), monitor(B, enabled=enabled)], None

        def active_paths():
            events.append("paths_after_enable" if enabled else "paths_before_enable")
            return ([path(A), path(B)] if enabled else [path(A)]), None

        def command(script):
            nonlocal enabled
            self.assertFalse("Enable-PnpDevice" in script and "Disable-PnpDevice" in script)
            if "Enable-PnpDevice" in script:
                events.append("enable")
                enabled = True
                return f"OK|{B}", "", 0
            self.assertIn("Disable-PnpDevice", script)
            events.append("disable")
            return f"OK|{A}", "", 0

        with patch.object(MonitorEngine, "get_monitors", side_effect=inventory), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             side_effect=active_paths), \
                patch.object(MonitorEngine, "_ps", side_effect=command):
            results = MonitorEngine.set_batch({A: "disable", B: "enable"})
        self.assertTrue(results[A][0], results[A][1])
        self.assertTrue(results[B][0], results[B][1])
        self.assertLess(events.index("enable"), events.index("paths_after_enable"))
        self.assertLess(events.index("paths_after_enable"), events.index("disable"))

    def test_hotplug_before_next_disable_stops_batch(self):
        inventory = [monitor(A), monitor(B), monitor(C)]
        snapshots = [([path(A), path(B), path(C)], None),
                     ([path(A), path(B), path(C)], None),
                     ([path(B)], None)]
        with patch.object(MonitorEngine, "get_monitors", return_value=(inventory, None)), \
                patch.object(ResolutionEngine, "get_active_display_paths", create=True,
                             side_effect=snapshots), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{A}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable", B: "disable"})
        self.assertTrue(results[A][0], results[A][1])
        self.assertFalse(results[B][0])
        self.assertEqual(command.call_count, 1)

    def test_inventory_failure_after_enable_dispatches_no_disable(self):
        inventories = [([monitor(A), monitor(B, enabled=False)], None), ([], "device query failed")]
        with patch.object(MonitorEngine, "get_monitors", side_effect=inventories), \
                patch.object(ResolutionEngine, "get_active_display_paths",
                             return_value=([path(A)], None)), \
                patch.object(MonitorEngine, "_ps", return_value=(f"OK|{B}", "", 0)) as command:
            results = MonitorEngine.set_batch({A: "disable", B: "enable"})
        self.assertFalse(results[A][0])
        self.assert_no_disable(command)


class MonitorEnumerationTests(unittest.TestCase):
    def test_nonzero_exit_is_not_accepted_even_with_json_output(self):
        data = [{"InstanceId": A, "Present": True, "ConfigManagerErrorCode": 0}]
        with patch.object(MonitorEngine, "_ps", return_value=(json.dumps(data), "query failed", 1)):
            monitors, error = MonitorEngine.get_monitors()
        self.assertEqual(monitors, [])
        self.assertIn("query failed", error)

    def test_unknown_properties_are_preserved_as_unknown(self):
        data = [{"InstanceId": A, "ConfigManagerErrorCode": 0},
                {"InstanceId": B, "Present": True, "ConfigManagerErrorCode": 31}]
        with patch.object(MonitorEngine, "_ps", return_value=(json.dumps(data), "", 0)):
            monitors, error = MonitorEngine.get_monitors()
        self.assertIsNone(error)
        self.assertIsNone(monitors[0]["present"])
        self.assertIsNone(monitors[1]["enabled"])


class ActivePathQueryTests(unittest.TestCase):
    def setUp(self):
        self.api = MagicMock()
        self.query_codes = [0]
        self.width = 1920
        self.interface_path = r"\\?\DISPLAY#PANEL_B#INSTANCE_B#{interface-guid}"
        self.api.GetDisplayConfigBufferSizes.side_effect = self.buffer_sizes
        self.api.QueryDisplayConfig.side_effect = self.query
        self.api.DisplayConfigGetDeviceInfo.side_effect = self.target_name

    def buffer_sizes(self, flags, path_count, mode_count):
        self.assertEqual(flags, 2)
        ctypes.cast(path_count, ctypes.POINTER(ctypes.c_uint32))[0] = 1
        ctypes.cast(mode_count, ctypes.POINTER(ctypes.c_uint32))[0] = 1
        return 0

    def query(self, flags, path_count, paths, mode_count, modes, topology):
        code = self.query_codes.pop(0)
        if code:
            return code
        paths[0].flags = 1
        paths[0].sourceInfo.id = 7
        paths[0].sourceInfo.modeInfoIdx = 0
        paths[0].targetInfo.targetAvailable = True
        modes[0].infoType = 1
        modes[0].id = 7
        modes[0].sourceMode.width = self.width
        modes[0].sourceMode.height = 1080
        return 0

    def target_name(self, header):
        name = ctypes.cast(header, ctypes.POINTER(_TARGET_NAME)).contents
        self.assertEqual(name.header.type, 2)
        name.monitorDevicePath = self.interface_path
        return 0

    def read_paths(self):
        with patch("engines.ctypes.WinDLL", create=True, return_value=self.api), \
                patch.object(ResolutionEngine, "_monitor_instance_id", return_value=B) as resolver:
            result = ResolutionEngine.get_active_display_paths()
        return result, resolver

    def test_active_path_uses_exact_interface_identity_and_positive_mode(self):
        (paths, error), resolver = self.read_paths()
        self.assertIsNone(error)
        self.assertEqual(paths, [path(B)])
        resolver.assert_called_once_with(self.interface_path)

    def test_hotplug_buffer_growth_retries_entire_snapshot(self):
        self.query_codes = [122, 0]
        (paths, error), _ = self.read_paths()
        self.assertIsNone(error)
        self.assertEqual(paths, [path(B)])
        self.assertEqual(self.api.GetDisplayConfigBufferSizes.call_count, 2)

    def test_query_failure_returns_explicit_error(self):
        self.query_codes = [5]
        (paths, error), resolver = self.read_paths()
        self.assertEqual(paths, [])
        self.assertIn("QueryDisplayConfig failed (code 5)", error)
        resolver.assert_not_called()

    def test_zero_size_active_mode_is_not_usable(self):
        self.width = 0
        (paths, error), resolver = self.read_paths()
        self.assertEqual(paths, [])
        self.assertIn("source mode is unknown", error)
        resolver.assert_not_called()


if __name__ == "__main__":
    unittest.main()
