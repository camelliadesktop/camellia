#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host tests for vm_tests.py's pure parts (H0d B1-B6)."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import vm_tests as vt  # noqa: E402


class CommandTest(unittest.TestCase):
    def test_boot_test_enforces_secure_boot_and_never_writes_the_image(self):
        cmd = " ".join(
            vt.qemu_boot_test_command("/image/a.img", "/tmp/vars.fd")
        )
        self.assertIn("OVMF_CODE_4M.secboot.fd", cmd)
        self.assertIn("smm=on", cmd)
        self.assertIn("driver=cfi.pflash01,property=secure,value=on", cmd)
        self.assertIn("snapshot=on,file=/image/a.img", cmd)
        self.assertNotIn("-qmp", cmd)

    def test_session_test_machine_has_a_gpu_qmp_and_room(self):
        cmd = vt.qemu_boot_test_command(
            "/image/a.img", "/tmp/vars.fd", "/shared/qmp.sock"
        )
        self.assertIn("unix:/shared/qmp.sock,server,nowait", cmd)
        self.assertEqual(cmd[cmd.index("-device") + 1], "virtio-vga")
        self.assertEqual(cmd[cmd.index("-m") + 1], "7168")
        self.assertIn(
            "driver=cfi.pflash01,property=secure,value=on", " ".join(cmd)
        )

    def test_session_test_boots_an_overlay_with_a_tablet(self):
        cmd = vt.qemu_boot_test_command(
            "/image/a.img",
            "/tmp/vars.fd",
            "/shared/qmp.sock",
            "/shared/d.qcow2",
        )
        self.assertIn("if=virtio,format=qcow2,file=/shared/d.qcow2", cmd)
        self.assertNotIn("/image/a.img", " ".join(cmd))
        self.assertIn("usb-tablet", cmd)

    def test_the_overlay_is_larger_than_the_image_and_backed_by_it(self):
        cmd = vt.session_overlay_command("/image/a.img", "/shared/d.qcow2")
        self.assertEqual(cmd[:2], ["qemu-img", "create"])
        self.assertEqual(cmd[cmd.index("-b") + 1], "/image/a.img")
        self.assertEqual(cmd[cmd.index("-F") + 1], "raw")
        self.assertEqual(cmd[-2:], ["/shared/d.qcow2", "16G"])


class DeveloperTest(unittest.TestCase):
    def test_network_prompt_lines(self):
        serial = (
            "[    6.1] camellia-network[812]: \x1b[0;1;39monline\x1b[0m\n"
            "[   30.2] camellia-network: no network: asking (nmtui-connect)\r\n"
            "[   61.0] camellia-network[812]: online after the prompt\r\n"
        )
        self.assertTrue(vt.ONLINE_LINE.search(serial))
        self.assertTrue(vt.NETWORK_PROMPT_LINE.search(serial))
        self.assertTrue(vt.ONLINE_AFTER_PROMPT_LINE.search(serial))
        self.assertFalse(vt.ONLINE_LINE.search(serial.splitlines()[2]))

    def test_the_session_machine_has_a_cable_to_unplug(self):
        cmd = vt.qemu_boot_test_command("/i/a.img", "/v", "/s/q", "/s/d.qcow2")
        self.assertEqual(cmd[cmd.index("-netdev") + 1], "user,id=n0")
        self.assertIn("virtio-net-pci,netdev=n0", cmd)

    def test_forwards_reach_the_machine(self):
        cmd = vt.qemu_boot_test_command(
            "/i/a.img",
            "/tmp/v.fd",
            "/s/q",
            "/s/d.qcow2",
            [(22, 22), (8022, 8022)],
        )
        self.assertEqual(
            cmd[cmd.index("-netdev") + 1],
            "user,id=n0,hostfwd=tcp::22-:22,hostfwd=tcp::8022-:8022",
        )
        # B1's boot test keeps QEMU's default card.
        self.assertNotIn("-netdev", vt.qemu_boot_test_command("/i/a.img", "/v"))

    def test_no_ssh_outside_developer_mode(self):
        skipped = (
            "systemd[1]: ssh.service - OpenBSD Secure Shell server skipped, unmet "
            "condition check ConditionKernelCommandLine=camellia.mode=developer\n"
        )
        self.assertTrue(vt.no_ssh_outside_developer(skipped))
        self.assertFalse(
            vt.no_ssh_outside_developer(
                skipped + "systemd[1]: Listening on ssh.socket - OpenBSD\n"
            )
        )
        self.assertFalse(vt.no_ssh_outside_developer("nothing about ssh\n"))

    def test_policy_verdict(self):
        good = (
            "Volume: 1.00\n"
            '  * node.name = "alsa_output.pci-0000_00_1b.0.analog-stereo"\n'
            "2\n  critical-action:      PowerOff\n"
        )
        self.assertTrue(all(ok for _, ok in vt.policy_verdict(good)))
        bad = "Volume: 0.40 [MUTED]\n0\n  critical-action:      HybridSleep\n"
        self.assertFalse(any(ok for _, ok in vt.policy_verdict(bad)))
        self.assertFalse(any(ok for _, ok in vt.policy_verdict("")))
        dummy = 'Volume: 1.00\n  * node.name = "auto_null"\n'
        self.assertFalse(vt.policy_verdict(dummy)[0][1])

    def test_ssh_takes_the_key_and_records_no_host_key(self):
        cmd = vt.ssh_command(28122, "camellia", "/k", "true")
        self.assertEqual(cmd[cmd.index("-p") + 1], "28122")
        self.assertEqual(cmd[cmd.index("-i") + 1], "/k")
        self.assertIn("UserKnownHostsFile=/dev/null", cmd)
        self.assertIn("BatchMode=yes", cmd)
        self.assertEqual(cmd[-2:], ["camellia@127.0.0.1", "true"])


class InputTest(unittest.TestCase):
    def test_typing(self):
        self.assertEqual(
            vt.key_presses("Ab c\t\n"),
            [["shift", "a"], ["b"], ["spc"], ["c"], ["tab"], ["ret"]],
        )

    def test_pointer_reaches_the_target_from_the_corner(self):
        path = vt.pointer_path((108, 193), (1280, 800))
        self.assertEqual(path[0], (0, 0))
        self.assertEqual(path.count((0, 0)), 3)
        self.assertEqual(path[-1], (640 + 108, 400 + 193))


class BootVerdictTest(unittest.TestCase):
    def test_secure_boot_and_login(self):
        serial = (
            "[    0.000000] secureboot: Secure boot enabled\n"
            "Debian GNU/Linux 13 camellia ttyS0\n\ncamellia login: "
        )
        self.assertEqual(vt.boot_verdict(serial), (True, True))

    def test_login_followed_by_a_message_on_its_line(self):
        serial = (
            "secureboot: Secure boot enabled\n"
            "camellia login: [   15.14] kauditd_printk_skb: 110 callbacks\n"
        )
        self.assertEqual(vt.boot_verdict(serial), (True, True))

    def test_nothing_seen(self):
        self.assertEqual(
            vt.boot_verdict("BdsDxe: failed to load Boot0001\n"), (False, False)
        )

    def test_secure_boot_off_is_reported(self):
        serial = (
            "[    0.000000] secureboot: Secure boot disabled\ncamellia login: "
        )
        self.assertEqual(vt.boot_verdict(serial), (False, True))


def ppm(width, height, pixel, background=None):
    """A P6 PPM of `pixel`, with `background` over everything but the centre."""
    rows = []
    for y in range(height):
        for x in range(width):
            inside = width // 4 <= x < 3 * width // 4 and (
                height // 4 <= y < 3 * height // 4
            )
            color = pixel if background is None or inside else background
            rows.append(bytes(color))
    return b"P6\n# QEMU\n%d %d\n255\n" % (width, height) + b"".join(rows)


class ScreenTest(unittest.TestCase):
    def test_pixel(self):
        image = ppm(8, 8, (30, 30, 30), (0, 0, 0))
        self.assertEqual(vt.ppm_pixel(image, 0, 0), (0, 0, 0))
        self.assertEqual(vt.ppm_pixel(image, 4, 4), (30, 30, 30))

    def test_a_full_screen_window_fills_it(self):
        self.assertTrue(vt.fills_screen(ppm(16, 10, (30, 30, 30))))

    def test_a_centred_window_does_not(self):
        self.assertFalse(vt.fills_screen(ppm(16, 10, (30, 30, 30), (0, 0, 0))))


class DesktopTest(unittest.TestCase):
    def test_the_greeters_grey_is_not_the_desktop(self):
        self.assertFalse(vt.is_desktop(ppm(16, 16, (30, 30, 30))))

    def test_the_wallpaper_is(self):
        self.assertTrue(vt.is_desktop(ppm(16, 16, (220, 40, 120))))


GRUB_SERIAL = (
    "      *Camellia          Try Camellia (Camellia saves nothing)     "
)


class MenuVerdictTest(unittest.TestCase):
    def test_an_operator_image_shows_developer_mode(self):
        serial = GRUB_SERIAL + "   Developer mode   "
        self.assertTrue(vt.menu_verdict(serial, distributable=False))
        self.assertFalse(vt.menu_verdict(serial, distributable=True))

    def test_a_distributable_image_does_not(self):
        self.assertTrue(vt.menu_verdict(GRUB_SERIAL, distributable=True))
        self.assertFalse(vt.menu_verdict(GRUB_SERIAL, distributable=False))

    def test_no_menu_is_a_failure(self):
        self.assertFalse(vt.menu_verdict("login:", distributable=True))


class SessionVerdictTest(unittest.TestCase):
    def test_launcher_and_power_key(self):
        serial = (
            "[   20.1] camellia-launch[812]: camellia-launch: emulator started "
            "(pid 900), QMP connected\n"
            "[  400.2] camellia-launch[812]: camellia-launch: power key: sent "
            "to the guest\n"
        )
        self.assertEqual(vt.session_verdict(serial), (True, True))

    def test_launcher_without_qmp_is_not_started(self):
        serial = "camellia-launch: QMP: no connection: refused\n"
        self.assertEqual(vt.session_verdict(serial), (False, False))


class KernelVerdictTest(unittest.TestCase):
    def test_the_backports_kernel_passes(self):
        serial = (
            "[    0.000000] Linux version 7.3.4+deb13-amd64 "
            "(debian-kernel@lists.debian.org)\n"
        )
        self.assertEqual(vt.kernel_verdict(serial), ((7, 3), True))

    def test_trixie_s_kernel_is_too_old_for_aemu_gpu_memory(self):
        serial = "[    0.000000] Linux version 6.12.121+deb13-amd64 (gcc)\n"
        self.assertEqual(vt.kernel_verdict(serial), ((6, 12), False))

    def test_6_13_is_the_first_that_maps_it(self):
        self.assertTrue(vt.kernel_verdict("Linux version 6.13.0 x")[1])

    def test_no_banner_fails(self):
        self.assertEqual(vt.kernel_verdict("login: "), (None, False))


class KeysVerdictTest(unittest.TestCase):
    def test_the_wm_s_count(self):
        out = (
            "core/session-manager/session:session/camellia_wm:\n"
            "  metadata:\n  payload:\n    root:\n      input:\n"
            "        keys_processed_total = 16\n"
        )
        self.assertEqual(vt.keys_verdict(out), 16)

    def test_no_answer_is_none(self):
        self.assertIsNone(vt.keys_verdict("Error: no target"))

    def test_each_chord_is_a_down_and_an_up_per_key(self):
        self.assertEqual(vt.CHORD_EVENTS, 14)


class SplitLoginTest(unittest.TestCase):
    def test_a_journal_line_inside_the_prompt(self):
        serial = (
            "Debian GNU/Linux 13 camellia ttyS0\n\n"
            "camellia[    7.009573] camellia-launch[610]: INFO | Warning\n"
            " login: [    7.009834] camellia-launch[610]: INFO | Warning\n"
        )
        self.assertTrue(vt.LOGIN_LINE.search(serial))

    def test_pam_s_login_lines_are_not_the_prompt(self):
        serial = "[ 6.0] login[503]: pam_unix(login:session): session opened\n"
        self.assertFalse(vt.LOGIN_LINE.search(serial))


if __name__ == "__main__":
    unittest.main()
