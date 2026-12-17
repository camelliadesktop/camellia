#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host tests for build_appliance.py's pure parts (H0d B1, B4)."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import build_appliance as ba  # noqa: E402


class VersionTest(unittest.TestCase):
    def test_clean_commit_is_twelve_hex_digits(self):
        self.assertEqual(
            ba.image_version("e249a14286241234abcd", False), "e249a1428624"
        )

    def test_uncommitted_changes_say_so(self):
        self.assertEqual(
            ba.image_version("e249a14286241234abcd", True), "e249a1428624-dirty"
        )

    def test_image_name(self):
        self.assertEqual(ba.image_name("abc"), "camellia-appliance-abc.img")

    def test_a_distributable_image_says_so(self):
        name = ba.image_name("abc", distributable=True)
        self.assertEqual(name, "camellia-appliance-abc-dist.img")
        self.assertTrue(ba.is_distributable("/out/" + name))
        self.assertFalse(ba.is_distributable("/out/camellia-appliance-abc.img"))


class DistributableTest(unittest.TestCase):
    def test_an_operator_image_allows_developer_mode_with_the_key(self):
        self.assertEqual(
            ba.developer_payload(False, True),
            ["developer-image", "authorized_keys"],
        )
        self.assertEqual(
            ba.developer_payload(False, False), ["developer-image"]
        )

    def test_a_distributable_image_carries_neither(self):
        self.assertEqual(ba.developer_payload(True, True), [])

    def test_a_distributable_menu_has_no_developer_mode(self):
        menu = ba.boot_menu(MKOSI_GRUB_CFG, distributable=True)
        self.assertNotIn("Developer mode", menu)
        self.assertNotIn("camellia.mode=developer", menu)
        self.assertIn("camellia.mode=try", menu)


class CommandTest(unittest.TestCase):
    def test_stage_is_a7s_uefi_boot_in_a_private_directory(self):
        cmd = ba.stage_command("/tmp/emu")
        self.assertIn("emu.instance_dir=/tmp/emu", cmd)
        for flag in (
            "--uefi",
            "--stage",
            "--vbmeta-key",
            "--vbmeta-key-metadata",
        ):
            self.assertIn(flag, cmd)
        self.assertEqual(cmd[cmd.index("--engine") + 1], "femu")
        # An operator's image: ffx embeds the builder's own key.
        self.assertFalse(any(arg.startswith("ssh.pub=") for arg in cmd))

    def test_a_distributable_disk_is_staged_with_the_keys_given(self):
        cmd = ba.stage_command("/tmp/emu", "/work/empty_authorized_keys")
        self.assertIn("ssh.pub=/work/empty_authorized_keys", cmd)
        # A global option: before the subcommand.
        self.assertLess(
            cmd.index("ssh.pub=/work/empty_authorized_keys"), cmd.index("emu")
        )

    def test_mkosi_gets_the_version_and_every_payload_tree(self):
        cmd = ba.mkosi_command("v1")
        self.assertEqual(cmd[cmd.index("--image-version") + 1], "v1")
        trees = [
            cmd[i + 1] for i, arg in enumerate(cmd) if arg == "--extra-tree"
        ]
        self.assertEqual(
            trees,
            [
                "/aemu:/opt/camellia/aemu",
                "/work/payload/fuchsia:/opt/camellia/fuchsia",
                "/work/payload/layer:/opt/camellia/layer",
                "/work/payload/efi:/efi",
                "/work/payload/system:/",
            ],
        )
        self.assertEqual(cmd[-1], "build")


MKOSI_GRUB_CFG = """set timeout=0
if [ "${grub_platform}" == "efi" ]; then
menuentry "camellia-appliance-6.12.121+deb13-amd64" {
    linux /camellia-appliance/6.12.121+deb13-amd64/vmlinuz root=PARTUUID=4aca console=tty0 audit=0
    initrd /camellia-appliance/initrd /camellia-appliance/6.12.121+deb13-amd64/kernel-modules.initrd
}
fi
"""


class BootMenuTest(unittest.TestCase):
    def test_three_entries_in_order_with_their_modes(self):
        menu = ba.boot_menu(MKOSI_GRUB_CFG)
        titles = [
            line.split('"')[1]
            for line in menu.splitlines()
            if line.startswith("menuentry")
        ]
        self.assertEqual(
            titles,
            [
                "Camellia",
                "Try Camellia (Camellia saves nothing)",
                "Developer mode",
            ],
        )
        linux = [
            l.strip()
            for l in menu.splitlines()
            if l.strip().startswith("linux")
        ]
        self.assertTrue(linux[0].endswith("audit=0 ${camellia_serial}"))
        self.assertTrue(
            linux[1].endswith(" camellia.mode=try ${camellia_serial}")
        )
        self.assertTrue(
            linux[2].endswith(" camellia.mode=developer ${camellia_serial}")
        )
        for line in linux:
            self.assertIn("root=PARTUUID=4aca", line)
        self.assertEqual(menu.count("kernel-modules.initrd"), 3)

    def test_the_kernel_gets_a_serial_console_only_where_grub_finds_one(self):
        menu = ba.boot_menu(MKOSI_GRUB_CFG)
        probe = menu.index("if serial --unit=0")
        self.assertLess(menu.index("set camellia_serial=\n"), probe)
        self.assertIn(
            'set camellia_serial="console=ttyS0,115200 '
            'systemd.journald.forward_to_console=1"',
            menu[probe:],
        )
        self.assertIn("export camellia_serial", menu)
        for line in menu.splitlines():
            if line.strip().startswith("linux"):
                self.assertNotIn("console=ttyS0", line)
                self.assertNotIn("forward_to_console", line)

    def test_journald_forwards_only_when_told_by_the_command_line(self):
        path = os.path.join(
            os.path.dirname(__file__),
            "mkosi/mkosi.extra/etc/systemd/journald.conf.d/camellia.conf",
        )
        with open(path, encoding="utf-8") as f:
            settings = [
                line.strip()
                for line in f
                if line.strip() and not line.startswith("#")
            ]
        self.assertNotIn("ForwardToConsole=yes", settings)
        self.assertIn("TTYPath=/dev/ttyS0", settings)

    def test_the_menu_waits_and_is_on_the_serial_console(self):
        menu = ba.boot_menu(MKOSI_GRUB_CFG)
        self.assertIn("set timeout=3", menu)
        self.assertIn("set default=0", menu)
        self.assertIn("terminal_output --append serial", menu)

    def test_a_config_without_an_entry_is_refused(self):
        with self.assertRaises(ValueError):
            ba.boot_menu("set timeout=0\n")

    def test_esp_offset(self):
        table = (
            '{"partitiontable": {"sectorsize": 512, "partitions": ['
            '{"start": 2048, "type": "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"},'
            '{"start": 1050624, "type": "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709"}'
            "]}}"
        )
        self.assertEqual(ba.esp_offset(table), 2048 * 512)


class BuilderTest(unittest.TestCase):
    def test_builder_tag_follows_the_containerfile(self):
        a = ba.builder_image("FROM debian\n")
        self.assertTrue(a.startswith("localhost/camellia-appliance-builder:"))
        self.assertEqual(a, ba.builder_image("FROM debian\n"))
        self.assertNotEqual(a, ba.builder_image("FROM debian\nRUN true\n"))

    def test_layer_is_built_as_the_launch_script_builds_it(self):
        cmd = ba.layer_build_command("/s/l.c", "/h", "/o/l.so")
        self.assertEqual(cmd[0], "gcc")
        self.assertIn("-shared", cmd)
        self.assertIn("-Werror", cmd)
        self.assertEqual(cmd[cmd.index("-I") + 1], "/h")
        self.assertEqual(cmd[cmd.index("-o") + 1], "/o/l.so")

    def test_layer_manifest_names_the_image_path(self):
        manifest = ba.layer_manifest("/opt/camellia/layer/l.so")
        self.assertEqual(
            manifest["layer"]["name"], "VK_LAYER_CAMELLIA_aemu_host"
        )
        self.assertEqual(
            manifest["layer"]["library_path"], "/opt/camellia/layer/l.so"
        )


class SourcesTest(unittest.TestCase):
    def test_aemu_revision(self):
        props = "Pkg.UserSrc=false\nPkg.Revision=35.4.6\nPkg.Path=emulator\n"
        self.assertEqual(ba.aemu_revision(props), "35.4.6")
        self.assertEqual(ba.aemu_revision("Pkg.Path=emulator\n"), "unknown")

    def test_sources_md_names_the_version_and_aemu(self):
        text = ba.sources_md("abc", "35.4.6")
        self.assertIn("appliance abc", text)
        self.assertIn("AEMU) 35.4.6", text)
        self.assertIn("GPL-2.0", text)


class BackportsTest(unittest.TestCase):
    """B7: the kernel (signed), Mesa and the firmware from trixie-backports,
    nothing else (mkosi's sandbox tree, read by its apt at build time)."""

    APT = os.path.join(os.path.dirname(__file__), "mkosi/mkosi.sandbox/etc/apt")

    def test_only_the_kernel_mesa_and_firmware_are_pinned(self):
        with open(
            os.path.join(self.APT, "preferences.d/camellia-backports")
        ) as f:
            fields = dict(
                line.split(": ", 1)
                for line in f.read().splitlines()
                if line and not line.startswith("#")
            )
        self.assertEqual(
            fields["Package"].split(),
            [
                "src:linux",
                "src:linux-signed-amd64",
                "src:linux-base",
                "src:mesa",
                "src:firmware-nonfree",
            ],
        )
        self.assertEqual(fields["Pin"], "release n=trixie-backports")

    def test_sof_sound_cards_get_alsa_s_ucm_profiles(self):
        with open(
            os.path.join(os.path.dirname(__file__), "mkosi/mkosi.conf")
        ) as f:
            packages = f.read().split()
        for package in ("alsa-ucm-conf", "alsa-topology-conf", "rtkit"):
            self.assertIn(package, packages)

    def test_the_source_is_debian_s_signed_archive(self):
        with open(
            os.path.join(self.APT, "sources.list.d/backports.sources")
        ) as f:
            text = f.read()
        self.assertIn("Suites: trixie-backports\n", text)
        self.assertIn(
            "Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg", text
        )


if __name__ == "__main__":
    unittest.main()
