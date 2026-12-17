#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host tests for the appliance launcher's pure parts (H0d B2)."""

import os
import struct
import sys
import unittest

sys.path.insert(
    0,
    os.path.join(
        os.path.dirname(os.path.abspath(__file__)),
        "mkosi",
        "mkosi.extra",
        "usr",
        "lib",
        "camellia",
    ),
)

import camellia_launch as cl  # noqa: E402

ICDS = {"intel_icd.json", "radeon_icd.json", "nouveau_icd.json", "lvp_icd.json"}


class GpuTest(unittest.TestCase):
    def test_intel(self):
        self.assertEqual(
            cl.pick_gpu(["0x8086\n"], ICDS),
            ("Intel", "/usr/share/vulkan/icd.d/intel_icd.json"),
        )

    def test_intel_is_preferred_over_a_discrete_gpu(self):
        self.assertEqual(
            cl.pick_gpu(["0x10de\n", "0x8086\n"], ICDS)[0], "Intel"
        )

    def test_amd_and_nvidia(self):
        self.assertEqual(cl.pick_gpu(["0x1002"], ICDS)[0], "AMD")
        self.assertEqual(cl.pick_gpu(["0x10DE"], ICDS)[0], "Nvidia")

    def test_a_virtual_gpu_or_a_missing_driver_is_swiftshader(self):
        self.assertIsNone(cl.pick_gpu(["0x1af4\n"], ICDS))
        self.assertIsNone(cl.pick_gpu([], ICDS))
        self.assertIsNone(cl.pick_gpu(["0x8086"], {"lvp_icd.json"}))


class HostTest(unittest.TestCase):
    def test_screen_size(self):
        out = (
            "Screen 0: minimum 320 x 200, current 2880 x 1800, maximum "
            "16384 x 16384\neDP-1 connected primary 2880x1800+0+0\n"
        )
        self.assertEqual(cl.screen_size(out), (2880, 1800))

    def test_no_screen_is_an_error(self):
        with self.assertRaises(ValueError):
            cl.screen_size("Can't open display\n")

    def test_memory_is_half_within_bounds(self):
        gib = 1024 * 1024
        self.assertEqual(cl.guest_memory_mb(16 * gib), 8192)
        self.assertEqual(cl.guest_memory_mb(32 * gib), 8192)
        self.assertEqual(cl.guest_memory_mb(8 * gib), 4096)
        self.assertEqual(cl.guest_memory_mb(2 * gib), 2048)

    def test_cpus_all_but_one(self):
        self.assertEqual(cl.guest_cpus(8), 7)
        self.assertEqual(cl.guest_cpus(1), 1)


def event(kind, code, value):
    """One evdev event, as read from /dev/input."""
    return struct.pack("llHHi", 0, 0, kind, code, value)


class PowerKeyTest(unittest.TestCase):
    def test_a_keyboard_and_a_power_button_have_it(self):
        # A laptop's "Power Button" device: only KEY_POWER (bit 116).
        self.assertTrue(cl.has_power_key("10000000000000 0"))
        # A full keyboard: four 64-bit words, bit 116 in the second from the end.
        self.assertTrue(
            cl.has_power_key(
                "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe"
            )
        )

    def test_a_mouse_has_not(self):
        self.assertFalse(cl.has_power_key("1f0000 0 0 0 0"))
        self.assertFalse(cl.has_power_key(""))
        self.assertFalse(cl.has_power_key("0"))

    def test_presses_are_counted_not_releases_or_repeats(self):
        data = (
            event(1, 116, 1)
            + event(0, 0, 0)
            + event(1, 116, 2)
            + event(1, 116, 0)
            + event(1, 30, 1)
            + event(1, 116, 1)
        )
        self.assertEqual(cl.power_key_presses(data), 2)
        self.assertEqual(cl.power_key_presses(b""), 0)

    def test_a_power_button_sends_the_keyboards_power_key_alone(self):
        # Power, then a sleep button's key (142): only the power key's
        # press and release go, as the keyboard path sends it (`help`).
        data = event(1, 116, 1) + event(1, 116, 0) + event(1, 142, 1)
        commands = cl.power_key_commands(data)
        self.assertEqual(
            [
                (
                    c["arguments"]["events"][0]["data"]["down"],
                    c["arguments"]["events"][0]["data"]["key"],
                )
                for c in commands
            ],
            [
                (True, {"type": "qcode", "data": "help"}),
                (False, {"type": "qcode", "data": "help"}),
            ],
        )
        self.assertEqual(cl.power_key_commands(event(1, 142, 1)), [])


class EmulatorTest(unittest.TestCase):
    def command(self, **overrides):
        args = dict(
            size=(2880, 1800),
            gpu=("Intel", "/usr/share/vulkan/icd.d/intel_icd.json"),
            memory_mb=8192,
            cpus=7,
            disk="/var/lib/camellia/fuchsia/disk.qcow2",
            persistent=True,
            ovmf_code="/opt/camellia/fuchsia/OVMF_CODE.fd",
            ovmf_vars="/opt/camellia/fuchsia/OVMF_VARS.fd",
            qmp_socket="/run/user/1000/camellia/qmp.sock",
            serial_log="/home/camellia/.local/state/camellia/guest-serial.log",
        )
        args.update(overrides)
        return cl.emulator_command(**args)

    def test_native_size_host_gpu_and_uefi_boot(self):
        cmd = self.command()
        self.assertEqual(cmd[0], "/opt/camellia/aemu/emulator")
        self.assertEqual(cmd[cmd.index("-gpu") + 1], "host")
        self.assertEqual(cmd[cmd.index("-window-size") + 1], "2880x1800")
        self.assertIn("-no-hidpi-scaling", cmd)
        self.assertEqual(cmd[cmd.index("-m") + 1], "8192M")
        self.assertEqual(cmd[cmd.index("-smp") + 1], "7")
        joined = " ".join(cmd)
        self.assertIn(
            "if=pflash,format=raw,readonly=on,file=/opt/camellia/fuchsia/OVMF_CODE.fd",
            joined,
        )
        self.assertIn(
            "file=/var/lib/camellia/fuchsia/disk.qcow2,format=qcow2", joined
        )
        self.assertIn(
            "unix:/run/user/1000/camellia/qmp.sock,server,nowait", cmd
        )

    def test_window_is_one_to_one_with_no_dialogs(self):
        cmd = self.command()
        for flag in ("-fixed-scale", "-no-nested-warnings", "-no-metrics"):
            self.assertIn(flag, cmd)

    def test_window_moves_to_the_origin(self):
        cmd = cl.window_move_command()
        self.assertEqual(cmd[0], "xdotool")
        self.assertIn("--sync", cmd)
        self.assertEqual(cmd[cmd.index("--name") + 1], "^Fuchsia Emulator")
        self.assertEqual(cmd[-3:], ["windowmove", "0", "0"])

    def test_persistent_disk_is_written_the_pristine_one_never(self):
        disk = [a for a in self.command() if a.startswith("file=")][0]
        self.assertNotIn("snapshot=on", disk)
        self.assertIn("cache=writeback", disk)
        disk = [
            a for a in self.command(persistent=False) if a.startswith("file=")
        ]
        self.assertIn("snapshot=on", disk[0])

    def test_keyboard_after_the_network_card(self):
        cmd = self.command()
        devices = [cmd[i + 1] for i, a in enumerate(cmd) if a == "-device"]
        net = next(
            i for i, d in enumerate(devices) if d.startswith("virtio-net")
        )
        self.assertGreater(devices.index("virtio-keyboard-pci"), net)

    def test_no_gpu_is_swiftshader(self):
        cmd = self.command(gpu=None)
        self.assertEqual(cmd[cmd.index("-gpu") + 1], "swiftshader_indirect")

    def test_environment_on_a_gpu_loads_the_layer_on_mesa_s_own_gl(self):
        env = cl.emulator_env(
            {"DISPLAY": ":0"},
            ("Intel", "/usr/share/vulkan/icd.d/intel_icd.json"),
            "/opt/camellia/layer",
        )
        self.assertEqual(env["DISPLAY"], ":0")
        self.assertEqual(
            env["VK_ICD_FILENAMES"], "/usr/share/vulkan/icd.d/intel_icd.json"
        )
        self.assertEqual(
            env["VK_INSTANCE_LAYERS"], "VK_LAYER_CAMELLIA_aemu_host"
        )
        self.assertEqual(env["VK_LAYER_PATH"], "/opt/camellia/layer")
        # B7: Mesa 26.1's zink cannot start through AEMU's loader.
        self.assertNotIn("MESA_LOADER_DRIVER_OVERRIDE", env)
        self.assertEqual(env["QEMU_AUDIO_DRV"], "pa")
        self.assertEqual(env["QEMU_PA_SAMPLES"], "1024")

    def test_environment_without_a_gpu_has_no_vulkan(self):
        env = cl.emulator_env({}, None, "/opt/camellia/layer")
        for key in (
            "VK_ICD_FILENAMES",
            "VK_INSTANCE_LAYERS",
            "MESA_LOADER_DRIVER_OVERRIDE",
        ):
            self.assertNotIn(key, env)


class WindowsTest(unittest.TestCase):
    def test_the_dialog_is_the_new_window(self):
        self.assertEqual(
            cl.new_windows("8388618\n8388615\n", "8388618\n8388615\n8388627\n"),
            ["8388627"],
        )
        self.assertEqual(cl.new_windows("1\n2\n", "1\n2\n"), [])
        self.assertEqual(cl.new_windows("", "5\n"), ["5"])


class ModeTest(unittest.TestCase):
    def test_modes(self):
        base = "BOOT_IMAGE=/vmlinuz root=PARTUUID=x console=tty0"
        self.assertEqual(cl.boot_mode(base), "camellia")
        self.assertEqual(cl.boot_mode(base + " camellia.mode=try"), "try")
        self.assertEqual(
            cl.boot_mode(base + " camellia.mode=developer"), "developer"
        )
        self.assertEqual(
            cl.boot_mode(base + " camellia.mode=bogus"), "camellia"
        )

    def test_a_distributable_image_has_no_developer_mode(self):
        base = "BOOT_IMAGE=/vmlinuz root=PARTUUID=x"
        self.assertEqual(
            cl.boot_mode(base + " camellia.mode=developer", False), "camellia"
        )
        self.assertEqual(
            cl.boot_mode(base + " camellia.mode=try", False), "try"
        )

    def test_developer_mode_forwards_the_guests_ssh(self):
        cmd = EmulatorTest.command(EmulatorTest(), developer=True)
        net = cmd[cmd.index("-netdev") + 1]
        self.assertIn("hostfwd=tcp::8022-:22", net)
        cmd = EmulatorTest.command(EmulatorTest())
        self.assertNotIn("hostfwd", cmd[cmd.index("-netdev") + 1])


class RestartTest(unittest.TestCase):
    def test_restarts_until_three_exits_in_the_window(self):
        self.assertTrue(cl.should_restart([100.0], 101.0))
        self.assertTrue(cl.should_restart([100.0, 110.0], 111.0))
        self.assertFalse(cl.should_restart([100.0, 110.0, 120.0], 121.0))

    def test_old_exits_are_forgotten(self):
        self.assertTrue(cl.should_restart([0.0, 10.0, 200.0], 201.0))


class NextStepTest(unittest.TestCase):
    def test_a_guest_power_off_powers_the_host_off(self):
        self.assertEqual(cl.next_step("poweroff", False, [], 5.0), "poweroff")

    def test_a_crash_restarts_until_the_limit(self):
        self.assertEqual(cl.next_step("exited", False, [4.0], 5.0), "restart")
        self.assertEqual(
            cl.next_step("exited", False, [1.0, 2.0, 3.0], 5.0), "give-up"
        )

    def test_never_restarts_into_a_stopping_host(self):
        self.assertEqual(cl.next_step("stopped", True, [], 5.0), "stop")
        # The emulator died with the X server before the signal was seen.
        self.assertEqual(cl.next_step("exited", True, [4.0], 5.0), "stop")


class DiskFullTest(unittest.TestCase):
    def test_a_write_with_no_space_is_a_full_disk(self):
        self.assertTrue(
            cl.disk_full(
                {
                    "event": "BLOCK_IO_ERROR",
                    "data": {
                        "device": "vdisk",
                        "operation": "write",
                        "action": "stop",
                        "nospace": True,
                        "reason": "No space left on device",
                    },
                }
            )
        )

    def test_other_io_errors_and_events_are_not(self):
        self.assertFalse(
            cl.disk_full(
                {
                    "event": "BLOCK_IO_ERROR",
                    "data": {
                        "operation": "read",
                        "action": "report",
                        "nospace": False,
                    },
                }
            )
        )
        self.assertFalse(cl.disk_full({"event": "STOP"}))
        self.assertFalse(cl.disk_full({"event": "BLOCK_IO_ERROR"}))

    def test_a_full_disk_never_restarts_the_emulator(self):
        self.assertEqual(cl.next_step("disk-full", False, [], 0), "disk-full")
        self.assertEqual(cl.next_step("disk-full", True, [], 0), "stop")


class SendTest(unittest.TestCase):
    def test_a_gone_emulator_drops_the_keys_and_does_not_raise(self):
        class Gone:
            def send(self, command):
                raise BrokenPipeError(32, "Broken pipe")

        class Alive:
            def __init__(self):
                self.sent = []

            def send(self, command):
                self.sent.append(command)

        self.assertFalse(cl.send_commands(Gone(), [{"execute": "x"}]))
        alive = Alive()
        self.assertTrue(cl.send_commands(alive, [{"execute": "x"}]))
        self.assertEqual(alive.sent, [{"execute": "x"}])


class PumpTest(unittest.TestCase):
    def test_a_device_that_goes_is_dropped_and_the_others_carry_on(self):
        import tempfile
        import threading

        # A directory is always ready to select() and fails to read()
        # (EISDIR), as an unplugged input device fails with ENODEV.
        gone = os.open(tempfile.gettempdir(), os.O_RDONLY)
        live_r, live_w = os.pipe()
        os.write(live_w, b"key")
        fds = [gone, live_r]
        got = []
        stop = threading.Event()

        def on_data(data):
            got.append(data)
            stop.set()

        cl.pump_devices(fds, stop, on_data, "test")
        self.assertEqual(got, [b"key"])
        self.assertEqual(fds, [live_r], "the failed device is dropped")
        with self.assertRaises(OSError):
            os.fstat(gone)  # and closed
        os.close(live_r)
        os.close(live_w)


class KeyboardTest(unittest.TestCase):
    """B7: keyboards reach the guest through QEMU's input-linux."""

    # A laptop's keyboard (atkbd) and its power button, from sysfs.
    ATKBD = "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe"
    POWER_BUTTON = "10000000000000 0"

    def test_a_keyboard_has_letters_space_and_ctrl(self):
        self.assertTrue(cl.is_keyboard(self.ATKBD))

    def test_a_power_button_is_not_a_keyboard(self):
        self.assertFalse(cl.is_keyboard(self.POWER_BUTTON))
        self.assertTrue(cl.has_power_key(self.POWER_BUTTON))

    def test_an_unreadable_bitmap_is_not_a_keyboard(self):
        self.assertFalse(cl.is_keyboard("unknown"))
        self.assertFalse(cl.is_keyboard(""))

    def events(self, *keys):
        return b"".join(
            cl.INPUT_EVENT.pack(0, 0, cl.EV_KEY, code, value)
            for code, value in keys
        )

    def sent(self, data):
        return [
            (
                c["arguments"]["events"][0]["data"]["key"]["data"],
                c["arguments"]["events"][0]["data"]["down"],
            )
            for c in cl.key_commands(data)
        ]

    def test_linux_code_l_is_sent_as_the_qkeycode_at_position_l(self):
        # AEMU hands the guest the QKeyCode's position: left Ctrl (29) is
        # `u`, S (31) is `o`.
        self.assertEqual(
            self.sent(self.events((29, 1), (31, 1), (31, 0), (29, 0))),
            [("u", True), ("o", True), ("o", False), ("u", False)],
        )

    def test_the_power_key_is_help_as_a4_found(self):
        self.assertEqual(cl.QKEYCODES[cl.LINUX_KEY_POWER], "help")
        self.assertEqual(self.sent(self.events((116, 1))), [("help", True)])

    def test_the_table_is_qemu_2_12_s(self):
        self.assertEqual(len(cl.QKEYCODES), 148)
        self.assertEqual(cl.QKEYCODES[25], "e")
        self.assertEqual(cl.QKEYCODES[22], "tab")

    def test_repeats_and_other_events_are_not_sent(self):
        data = self.events((30, 2)) + cl.INPUT_EVENT.pack(0, 0, 0, 0, 0)
        self.assertEqual(self.sent(data), [])

    def test_codes_past_the_table_are_dropped(self):
        self.assertEqual(self.sent(self.events((224, 1))), [])


if __name__ == "__main__":
    unittest.main()
