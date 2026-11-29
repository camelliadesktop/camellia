#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host unit tests for src/camellia/tools/mklive.py (H0b).

    python3 src/camellia/tools/test_mklive.py
"""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import mklive  # noqa: E402


def make_synthetic_zbi(
    *,
    include_ramdisk: bool = True,
    compressed: bool = True,
    ramdisk_payload: bytes = b"zstd-fake-fxfs-payload-bytes",
    ramdisk_uncompressed_size: int = 1049141248,
) -> bytes:
    """Build a minimal valid ZBI container in memory for testing `inspect_zbi`."""
    items = bytearray()

    # Always include a small CMDLINE item first.
    cmdline = b"TERM=uart\x00"
    cmdline_hdr = mklive.ZBI_HEADER_STRUCT.pack(
        0x4C444D43,  # ZBI_TYPE_CMDLINE
        len(cmdline),
        0,
        mklive.ZBI_FLAGS_VERSION,
        0,
        0,
        mklive.ZBI_ITEM_MAGIC,
        0x4A87E8D6,  # ZBI_ITEM_NO_CRC32
    )
    items.extend(cmdline_hdr)
    items.extend(cmdline)
    while len(items) % mklive.ZBI_ALIGNMENT != 0:
        items.append(0)

    if include_ramdisk:
        flags = mklive.ZBI_FLAGS_VERSION
        if compressed:
            flags |= mklive.ZBI_FLAGS_STORAGE_COMPRESSED
        rd_hdr = mklive.ZBI_HEADER_STRUCT.pack(
            mklive.ZBI_TYPE_STORAGE_RAMDISK,
            len(ramdisk_payload),
            ramdisk_uncompressed_size,
            flags,
            0,
            0,
            mklive.ZBI_ITEM_MAGIC,
            0x4A87E8D6,
        )
        items.extend(rd_hdr)
        items.extend(ramdisk_payload)
        while len(items) % mklive.ZBI_ALIGNMENT != 0:
            items.append(0)

    container_hdr = mklive.ZBI_HEADER_STRUCT.pack(
        mklive.ZBI_TYPE_CONTAINER,
        len(items),
        mklive.ZBI_CONTAINER_MAGIC,
        mklive.ZBI_FLAGS_VERSION,
        0,
        0,
        mklive.ZBI_ITEM_MAGIC,
        0x4A87E8D6,
    )
    return bytes(container_hdr) + bytes(items)


class AbrTests(unittest.TestCase):
    def test_matches_mkinstaller_golden_vector(self):
        # Exact 32-byte ABR vector from scripts/mkinstaller/mkinstaller.py:574-575
        expected = (
            b"\x00\x41\x42\x30\x02\x01\x00\x00\x0f\x00\x00\x00\x0e\x00\x00\x00\x00"
            b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x6b\xa3\x22\x12"
        )
        actual = mklive.encode_abr_data(
            mklive.AbrSlotData(
                priority=15, tries_remaining=0, successful_boot=0
            ),
            mklive.AbrSlotData(
                priority=14, tries_remaining=0, successful_boot=0
            ),
            version_major=2,
            version_minor=1,
        )
        self.assertEqual(actual, expected)

    def test_recovery_only_abr_round_trips_and_never_mutates_across_25_boots(
        self,
    ):
        abr = mklive.encode_abr_recovery_only()
        self.assertEqual(len(abr), 32)
        slot_a, slot_b, one_shot, major, minor = mklive.decode_abr_data(abr)
        self.assertEqual(major, mklive.ABR_MAJOR_VERSION)
        self.assertEqual(minor, mklive.ABR_MINOR_VERSION)
        self.assertEqual(one_shot, 0)
        self.assertEqual(slot_a.priority, 0)
        self.assertEqual(slot_b.priority, 0)

        current = abr
        for boot_num in range(25):
            slot, updated, changed = mklive.simulate_abr_get_boot_slot(current)
            self.assertEqual(slot, "_r", f"boot {boot_num} did not pick _r")
            self.assertFalse(changed, f"boot {boot_num} mutated durable_boot")
            self.assertEqual(updated, abr)
            current = updated

    def test_decode_rejects_bad_crc_and_bad_magic(self):
        abr = bytearray(mklive.encode_abr_recovery_only())
        abr[-1] ^= 0xFF
        with self.assertRaisesRegex(ValueError, "CRC32 mismatch"):
            mklive.decode_abr_data(bytes(abr))

        bad_magic = b"XXXX" + mklive.encode_abr_recovery_only()[4:]
        with self.assertRaisesRegex(ValueError, "CRC32 mismatch"):
            mklive.decode_abr_data(bad_magic)


class ZbiInspectionTests(unittest.TestCase):
    def test_accepts_compressed_ramdisk_zbi(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "live.zbi"
            payload = b"compressed-fxfs-data" * 10
            p.write_bytes(
                make_synthetic_zbi(
                    include_ramdisk=True,
                    compressed=True,
                    ramdisk_payload=payload,
                    ramdisk_uncompressed_size=1049141248,
                )
            )
            info = mklive.inspect_zbi(p)
            self.assertEqual(info.ramdisk_compressed_bytes, len(payload))
            self.assertEqual(info.ramdisk_uncompressed_bytes, 1049141248)
            self.assertEqual(info.item_count, 2)

    def test_rejects_partition_mode_zbi_without_ramdisk(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "partition.zbi"
            p.write_bytes(make_synthetic_zbi(include_ramdisk=False))
            with self.assertRaisesRegex(
                ValueError, "does not contain a ZBI_TYPE_STORAGE_RAMDISK"
            ):
                mklive.inspect_zbi(p)

    def test_rejects_uncompressed_ramdisk_zbi(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "uncompressed.zbi"
            p.write_bytes(
                make_synthetic_zbi(include_ramdisk=True, compressed=False)
            )
            with self.assertRaisesRegex(
                ValueError, "ZBI_FLAGS_STORAGE_COMPRESSED"
            ):
                mklive.inspect_zbi(p)

    def test_inject_ssh_authorized_keys_idempotent_and_replaceable(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "live.zbi"
            p.write_bytes(
                make_synthetic_zbi(include_ramdisk=True, compressed=True)
            )
            info0 = mklive.inspect_zbi(p)
            self.assertFalse(info0.has_ssh_authorized_keys)
            self.assertEqual(info0.item_count, 2)

            key1 = b"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI test@host\n"
            self.assertTrue(mklive.inject_ssh_authorized_keys_into_zbi(p, key1))
            info1 = mklive.inspect_zbi(p)
            self.assertTrue(info1.has_ssh_authorized_keys)
            self.assertEqual(info1.item_count, 3)

            # Second call with identical key must be a no-op.
            size_after_first = p.stat().st_size
            self.assertFalse(
                mklive.inject_ssh_authorized_keys_into_zbi(p, key1)
            )
            self.assertEqual(p.stat().st_size, size_after_first)

            # Calling with a new key replaces the trailing item in-place without growing item_count.
            key2 = b"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI rotated@host\n"
            self.assertTrue(mklive.inject_ssh_authorized_keys_into_zbi(p, key2))
            info2 = mklive.inspect_zbi(p)
            self.assertTrue(info2.has_ssh_authorized_keys)
            self.assertEqual(info2.item_count, 3)


class GptPlanAndWriteTests(unittest.TestCase):
    def test_gpt_plan_layout_and_alignment(self):
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            esp = td_path / "esp.blk"
            zbi = td_path / "fuchsia.zbi"
            vbmeta = td_path / "fuchsia.vbmeta"
            esp.write_bytes(b"\x00" * (1024 * 1024))
            zbi.write_bytes(make_synthetic_zbi())
            vbmeta.write_bytes(b"AVB0" + b"\x00" * 500)

            plan = mklive.plan_gpt(
                esp_path=esp, zbi_path=zbi, vbmeta_path=vbmeta
            )
            labels = [p.label for p in plan.partitions]
            self.assertEqual(
                labels,
                [
                    "bootloader",
                    "zircon_r",
                    "vbmeta_r",
                    "zircon_a",
                    "vbmeta_a",
                    "durable_boot",
                ],
            )
            self.assertEqual(
                plan.partitions[0].type_guid, mklive.GPT_EFI_SYSTEM_GUID
            )
            self.assertEqual(
                plan.partitions[1].type_guid, mklive.GPT_ZIRCON_ABR_TYPE_GUID
            )
            self.assertEqual(
                plan.partitions[3].type_guid, mklive.GPT_ZIRCON_ABR_TYPE_GUID
            )
            self.assertEqual(
                plan.partitions[5].type_guid, mklive.GPT_DURABLE_BOOT_TYPE_GUID
            )

            expected_offset = mklive.GPT_SECTORS * mklive.SECTOR_SIZE
            for part in plan.partitions:
                self.assertEqual(part.offset_bytes, expected_offset)
                self.assertEqual(part.offset_bytes % mklive.SECTOR_SIZE, 0)
                self.assertEqual(part.size_bytes % mklive.SECTOR_SIZE, 0)
                expected_offset += part.size_bytes

            self.assertEqual(
                plan.total_bytes,
                expected_offset + mklive.GPT_SECTORS * mklive.SECTOR_SIZE,
            )

    def test_write_live_image_with_cgpt(self):
        fuchsia_root = Path(__file__).resolve().parents[3]
        cgpt_bin = mklive.find_cgpt(fuchsia_root)

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            esp = td_path / "esp.blk"
            zbi = td_path / "fuchsia.zbi"
            vbmeta = td_path / "fuchsia.vbmeta"
            out_img = td_path / "live.img"

            esp.write_bytes(b"ESP!" + b"\x00" * 4092)
            zbi.write_bytes(make_synthetic_zbi())
            vbmeta.write_bytes(b"AVB0" + b"\x00" * 252)

            rc = mklive.main(
                [
                    "--esp",
                    str(esp),
                    "--zbi",
                    str(zbi),
                    "--vbmeta",
                    str(vbmeta),
                    "-o",
                    str(out_img),
                ]
            )
            self.assertEqual(rc, 0)
            self.assertTrue(out_img.is_file())

            # Refuses to overwrite without --force.
            rc_no_force = mklive.main(
                [
                    "--esp",
                    str(esp),
                    "--zbi",
                    str(zbi),
                    "--vbmeta",
                    str(vbmeta),
                    "-o",
                    str(out_img),
                ]
            )
            self.assertEqual(rc_no_force, 1)

            # Verify GPT table with `cgpt show`.
            show = subprocess.run(
                [str(cgpt_bin), "show", str(out_img)],
                check=True,
                capture_output=True,
                text=True,
            ).stdout
            for label in (
                "bootloader",
                "zircon_r",
                "vbmeta_r",
                "zircon_a",
                "vbmeta_a",
                "durable_boot",
            ):
                self.assertIn(label, show)

            # Verify durable_boot bytes inside the written image.
            plan = mklive.plan_gpt(
                esp_path=esp, zbi_path=zbi, vbmeta_path=vbmeta
            )
            durable_part = plan.partitions[-1]
            with out_img.open("rb") as f:
                f.seek(durable_part.offset_bytes)
                durable_bytes = f.read(32)
            self.assertEqual(durable_bytes, mklive.encode_abr_recovery_only())


class SafetyCheckTests(unittest.TestCase):
    def test_is_device_mounted_detects_whole_disk_and_partitions(self):
        fake_mounts = (
            "/dev/nvme0n1p2 / ext4 rw,relatime 0 0\n"
            "/dev/sdb1 /media/usb vfat rw 0 0\n"
        )
        self.assertEqual(
            len(mklive.is_device_mounted(Path("/dev/sdb"), fake_mounts)), 1
        )
        self.assertEqual(
            len(mklive.is_device_mounted(Path("/dev/sdc"), fake_mounts)), 0
        )
        self.assertEqual(
            len(mklive.is_device_mounted(Path("/dev/nvme0n1"), fake_mounts)), 1
        )

    def test_set_assembly_override_in_args_gn_round_trips(self):
        orig = (
            'import("//boards/x64.gni")\n'
            'product_assembly_overrides_label = "//local:camellia_standalone"\n'
        )
        live = mklive.set_assembly_override_in_args_gn(
            orig, "//local:camellia_live"
        )
        self.assertIn(
            'product_assembly_overrides_label = "//local:camellia_live"', live
        )
        restored = mklive.set_assembly_override_in_args_gn(
            live, "//local:camellia_standalone"
        )
        self.assertEqual(restored, orig)


if __name__ == "__main__":
    unittest.main()
