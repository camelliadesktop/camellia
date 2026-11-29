#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""H0b: Build a bootable Camellia live USB stick or raw disk image.

    # Write a USB stick from an existing out/camellia-live bundle:
    fx list-usb-disks
    python3 src/camellia/tools/mklive.py --build-dir out/camellia-live /dev/sdX

    # Write a raw disk image file (for QEMU or dd):
    python3 src/camellia/tools/mklive.py --build-dir out/camellia-live -f -o out/camellia-live.usb.img

    # One-command incremental rebuild after editing Camellia code, then write:
    python3 src/camellia/tools/mklive.py --assemble -f -o out/camellia-live.usb.img
    python3 src/camellia/tools/mklive.py --assemble /dev/sdX

Design doc: src/camellia/documentation/h0b_live_usb.md.

The image is assembled from a build configured with
`--assembly-override=//local:camellia_live` (`netboot_mode = true`), where the
full non-sparse Fxfs image is embedded inside `fuchsia.zbi` as a zstd-compressed
`ZBI_TYPE_STORAGE_RAMDISK` item.

Partition layout on the stick:
  1. bootloader    EFI System Partition (gigaboot, \EFI\BOOT\BOOTX64.EFI)
  2. zircon_r      RAM-disk fuchsia.zbi (primary boot slot; passes zvb.current_slot=_r)
  3. vbmeta_r      fuchsia.vbmeta
  4. zircon_a      RAM-disk fuchsia.zbi (redundant copy)
  5. vbmeta_a      fuchsia.vbmeta (redundant copy)
  6. durable_boot  32-byte AbrData with slots A and B marked unbootable (priority=0)

Why `zircon_r` is the active boot slot (h0b_live_usb.md section 3.6, O1):
  - With both A and B at priority=0 in `durable_boot`, gigaboot's `AbrGetBootSlot`
    (`src/firmware/lib/abr/flow.c`) selects `kAbrSlotIndexR` on every boot without
    decrementing any tries counter or writing back to the USB stick.
  - Gigaboot appends `zvb.current_slot=_r`. When `system-update-committer` starts,
    `PolicyEngine::build` (`src/sys/pkg/bin/system-update-committer/src/metadata/policy.rs`)
    sees `Configuration::Recovery` and returns `State::NoOp` without ever reading,
    writing, or rebooting over the NUC's internal SSD `durable_boot`.

Pure Python stdlib; uses Fuchsia's prebuilt `cgpt` to write the GPT headers.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import stat
import struct
import subprocess
import sys
import time
import zlib
from dataclasses import dataclass
from pathlib import Path

SECTOR_SIZE = 512
GPT_SECTORS = 2048  # 1 MiB reserved at start and end for primary/backup GPT
FAT32_MIN_SIZE = (
    63 * 1024 * 1024
)  # 63 MiB minimum ESP partition size for gigaboot
VBMETA_MIN_SIZE = 64 * 1024  # 64 KiB
DURABLE_BOOT_SIZE = 64 * 1024  # 64 KiB

# GPT type GUIDs (zircon/system/public/zircon/hw/gpt.h and UEFI spec).
GPT_EFI_SYSTEM_GUID = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
GPT_ZIRCON_ABR_TYPE_GUID = "9B37FFF6-2E58-466A-983A-F7926D0B04E0"
GPT_VBMETA_ABR_TYPE_GUID = "421A8BFC-85D9-4D85-ACDA-B64EEC0133E9"
GPT_DURABLE_BOOT_TYPE_GUID = "A409E16B-78AA-4ACC-995C-302352621A41"

# ZBI constants (sdk/lib/zbi-format/include/lib/zbi-format/zbi.h).
ZBI_ALIGNMENT = 8
ZBI_HEADER_STRUCT = struct.Struct("<IIIIIIII")
ZBI_TYPE_CONTAINER = 0x544F4F42  # 'BOOT'
ZBI_TYPE_STORAGE_RAMDISK = 0x4B534452  # 'RDSK'
ZBI_TYPE_BOOTLOADER_FILE = 0x4C465442  # 'BTFL'
ZBI_CONTAINER_MAGIC = 0x868CF7E6
ZBI_ITEM_MAGIC = 0xB5781729
ZBI_ITEM_NO_CRC32 = 0x4A87E8D6
ZBI_FLAGS_VERSION = 1 << 16
ZBI_FLAGS_CRC32 = 1 << 17
ZBI_FLAGS_STORAGE_COMPRESSED = 1 << 0
SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME = b"ssh.authorized_keys"

# ABR constants (src/firmware/lib/abr/include/lib/abr/data.h).
ABR_MAGIC = b"\x00AB0"
ABR_MAJOR_VERSION = 2
ABR_MINOR_VERSION = 3
ABR_MAX_PRIORITY = 15
ABR_MAX_TRIES_REMAINING = 7
ABR_SLOT_STRUCT = struct.Struct("<BBBB")
ABR_HEADER_WITHOUT_CRC_STRUCT = struct.Struct("<4sBB2s4s4sB11s")
ABR_DATA_SIZE = 32

# AVB VBMeta magic.
AVB_MAGIC = b"AVB0"


@dataclass(frozen=True)
class AbrSlotData:
    """Per-slot A/B metadata record (`AbrSlotData` in `lib/abr/data.h`)."""

    priority: int = 0
    tries_remaining: int = 0
    successful_boot: int = 0
    unbootable_reason: int = 0

    def to_bytes(self) -> bytes:
        for name, val, limit in (
            ("priority", self.priority, ABR_MAX_PRIORITY),
            ("tries_remaining", self.tries_remaining, ABR_MAX_TRIES_REMAINING),
            ("successful_boot", self.successful_boot, 255),
            ("unbootable_reason", self.unbootable_reason, 255),
        ):
            if not (0 <= val <= limit):
                raise ValueError(f"{name}={val} out of range [0, {limit}]")
        return ABR_SLOT_STRUCT.pack(
            self.priority,
            self.tries_remaining,
            self.successful_boot,
            self.unbootable_reason,
        )

    @classmethod
    def from_bytes(cls, data: bytes) -> AbrSlotData:
        if len(data) != ABR_SLOT_STRUCT.size:
            raise ValueError(f"expected 4-byte slot data, got {len(data)}")
        p, t, s, r = ABR_SLOT_STRUCT.unpack(data)
        return cls(
            priority=p,
            tries_remaining=t,
            successful_boot=s,
            unbootable_reason=r,
        )


def encode_abr_data(
    slot_a: AbrSlotData,
    slot_b: AbrSlotData,
    *,
    one_shot_flags: int = 0,
    version_major: int = ABR_MAJOR_VERSION,
    version_minor: int = ABR_MINOR_VERSION,
) -> bytes:
    """Serialize a 32-byte `AbrData` struct with big-endian CRC32 (`flow.c:64`)."""
    body = ABR_HEADER_WITHOUT_CRC_STRUCT.pack(
        ABR_MAGIC,
        version_major,
        version_minor,
        b"\x00\x00",
        slot_a.to_bytes(),
        slot_b.to_bytes(),
        one_shot_flags,
        b"\x00" * 11,
    )
    crc = zlib.crc32(body) & 0xFFFFFFFF
    return body + struct.pack(">I", crc)


def decode_abr_data(
    buf: bytes,
) -> tuple[AbrSlotData, AbrSlotData, int, int, int]:
    """Validate and deserialize a 32-byte `AbrData` buffer."""
    if len(buf) < ABR_DATA_SIZE:
        raise ValueError(
            f"AbrData buffer too short: {len(buf)} < {ABR_DATA_SIZE}"
        )
    raw = buf[:ABR_DATA_SIZE]
    body = raw[:28]
    (expected_crc,) = struct.unpack(">I", raw[28:32])
    actual_crc = zlib.crc32(body) & 0xFFFFFFFF
    if actual_crc != expected_crc:
        raise ValueError(
            f"AbrData CRC32 mismatch: expected 0x{expected_crc:08x}, got 0x{actual_crc:08x}"
        )
    (
        magic,
        major,
        minor,
        _res1,
        slot_a_b,
        slot_b_b,
        one_shot,
        _res2,
    ) = ABR_HEADER_WITHOUT_CRC_STRUCT.unpack(body)
    if magic != ABR_MAGIC:
        raise ValueError(f"AbrData magic mismatch: {magic!r}")
    if major > ABR_MAJOR_VERSION:
        raise ValueError(f"Unsupported AbrData major version: {major}")
    return (
        AbrSlotData.from_bytes(slot_a_b),
        AbrSlotData.from_bytes(slot_b_b),
        one_shot,
        major,
        minor,
    )


def encode_abr_recovery_only() -> bytes:
    """Return 32-byte `AbrData` with slots A and B in canonical unbootable state.

    Matches `InitializeMetadata` in `src/firmware/lib/abr/test/libabr_test.cc`:
    both slots have `priority=0, tries_remaining=0, successful_boot=0`.
    `AbrGetBootSlot` (`flow.c:266-305`) returns `kAbrSlotIndexR` on every boot
    without mutating metadata (`abr_data == abr_data_orig`).
    """
    unbootable = AbrSlotData(
        priority=0,
        tries_remaining=0,
        successful_boot=0,
        unbootable_reason=0,
    )
    return encode_abr_data(unbootable, unbootable)


def simulate_abr_get_boot_slot(abr_bytes: bytes) -> tuple[str, bytes, bool]:
    """Simulate `AbrGetBootSlot(&ops, update_metadata=true)` from `lib/abr/flow.c`.

    Returns `(slot_suffix, updated_abr_bytes, metadata_changed)`.
    Used by host unit tests to prove 20+ consecutive boots never mutate the
    stick's `durable_boot` or switch away from `_r`.
    """
    slot_a, slot_b, one_shot, major, minor = decode_abr_data(abr_bytes)

    def normalize(s: AbrSlotData) -> AbrSlotData:
        if s.priority > 0:
            tries = s.tries_remaining
            succ = s.successful_boot
            if tries > 0 and succ != 0:
                tries = ABR_MAX_TRIES_REMAINING
                succ = 0
            prio = min(s.priority, ABR_MAX_PRIORITY)
            tries = min(tries, ABR_MAX_TRIES_REMAINING)
            return AbrSlotData(prio, tries, succ, s.unbootable_reason)
        return AbrSlotData(0, 0, 0, s.unbootable_reason)

    norm_a = normalize(slot_a)
    norm_b = normalize(slot_b)

    def is_bootable(s: AbrSlotData) -> bool:
        return s.priority > 0 and (
            s.successful_boot != 0 or s.tries_remaining > 0
        )

    prio_a = norm_a.priority if is_bootable(norm_a) else 0
    prio_b = norm_b.priority if is_bootable(norm_b) else 0

    if prio_b > prio_a:
        slot = "_b"
    elif prio_a > 0:
        slot = "_a"
    else:
        slot = "_r"

    mut_a = norm_a
    mut_b = norm_b
    if slot == "_a" and mut_a.successful_boot == 0:
        tries = mut_a.tries_remaining - 1
        reason = 1 if tries == 0 else mut_a.unbootable_reason
        mut_a = AbrSlotData(mut_a.priority, tries, 0, reason)
    elif slot == "_b" and mut_b.successful_boot == 0:
        tries = mut_b.tries_remaining - 1
        reason = 1 if tries == 0 else mut_b.unbootable_reason
        mut_b = AbrSlotData(mut_b.priority, tries, 0, reason)

    new_bytes = encode_abr_data(
        mut_a,
        mut_b,
        one_shot_flags=one_shot,
        version_major=major,
        version_minor=minor,
    )
    return slot, new_bytes, (new_bytes != abr_bytes[:ABR_DATA_SIZE])


@dataclass(frozen=True)
class ZbiRamdiskInfo:
    """Summary of a ZBI container and its embedded `STORAGE_RAMDISK` item."""

    total_zbi_bytes: int
    ramdisk_compressed_bytes: int
    ramdisk_uncompressed_bytes: int
    item_count: int
    has_ssh_authorized_keys: bool = False


def encode_bootloader_file_zbi_item(
    filename: bytes, file_bytes: bytes
) -> bytes:
    """Encode a `ZBI_TYPE_BOOTLOADER_FILE` item (`name_len || name || payload`).

    On boot, `sshd-host` calls `fuchsia.boot.Items/GetBootloaderFile` for
    `"ssh.authorized_keys"` (`src/developer/sshd-host/authorized_keys.cc:32-91`)
    and writes `/data/ssh/authorized_keys` into the RAM-disk `/data`, enabling
    both `sshd` (port 22) and `remote-control` (RCS).
    """
    if not (1 <= len(filename) <= 255):
        raise ValueError(
            f"Bootloader filename length {len(filename)} must be in [1, 255]"
        )
    payload = bytes([len(filename)]) + filename + file_bytes
    length = len(payload)
    flags = ZBI_FLAGS_VERSION | ZBI_FLAGS_CRC32
    header_zero_crc = ZBI_HEADER_STRUCT.pack(
        ZBI_TYPE_BOOTLOADER_FILE,
        length,
        0,
        flags,
        0,
        0,
        ZBI_ITEM_MAGIC,
        0,
    )
    crc = zlib.crc32(payload, zlib.crc32(header_zero_crc)) & 0xFFFFFFFF
    header = ZBI_HEADER_STRUCT.pack(
        ZBI_TYPE_BOOTLOADER_FILE,
        length,
        0,
        flags,
        0,
        0,
        ZBI_ITEM_MAGIC,
        crc,
    )
    aligned_len = (length + (ZBI_ALIGNMENT - 1)) & ~(ZBI_ALIGNMENT - 1)
    padding = b"\x00" * (aligned_len - length)
    return header + payload + padding


def inject_ssh_authorized_keys_into_zbi(
    zbi_path: Path, ssh_keys_bytes: bytes
) -> bool:
    """Ensure `zbi_path` contains a `ZBI_TYPE_BOOTLOADER_FILE` item for `ssh.authorized_keys`.

    Returns `True` if `zbi_path` was modified (meaning `fuchsia.vbmeta` must be
    re-signed), or `False` if the exact `ssh.authorized_keys` payload was
    already present.
    """
    if not ssh_keys_bytes.strip():
        raise ValueError("ssh_authorized_keys content is empty")

    expected_payload = (
        bytes([len(SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME)])
        + SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME
        + ssh_keys_bytes
    )

    with zbi_path.open("r+b") as f:
        hdr = f.read(ZBI_HEADER_STRUCT.size)
        if len(hdr) < ZBI_HEADER_STRUCT.size:
            raise ValueError(f"{zbi_path}: file too small to be a ZBI")
        (
            c_type,
            c_len,
            c_extra,
            c_flags,
            r0,
            r1,
            c_magic,
            crc,
        ) = ZBI_HEADER_STRUCT.unpack(hdr)
        if (
            c_type != ZBI_TYPE_CONTAINER
            or c_extra != ZBI_CONTAINER_MAGIC
            or c_magic != ZBI_ITEM_MAGIC
            or (c_flags & ZBI_FLAGS_VERSION) == 0
        ):
            raise ValueError(f"{zbi_path}: invalid ZBI container header")

        container_end = ZBI_HEADER_STRUCT.size + c_len
        offset = ZBI_HEADER_STRUCT.size
        existing_ssh_item_offset: int | None = None

        while offset + ZBI_HEADER_STRUCT.size <= container_end:
            f.seek(offset)
            ihdr = f.read(ZBI_HEADER_STRUCT.size)
            (
                i_type,
                i_len,
                _i_extra,
                i_flags,
                _ir0,
                _ir1,
                i_magic,
                _icrc,
            ) = ZBI_HEADER_STRUCT.unpack(ihdr)
            if i_magic != ZBI_ITEM_MAGIC or (i_flags & ZBI_FLAGS_VERSION) == 0:
                raise ValueError(
                    f"{zbi_path}: corrupt ZBI item header at offset {offset}"
                )
            aligned_len = (i_len + (ZBI_ALIGNMENT - 1)) & ~(ZBI_ALIGNMENT - 1)
            next_offset = offset + ZBI_HEADER_STRUCT.size + aligned_len
            if i_type == ZBI_TYPE_BOOTLOADER_FILE and i_len >= 1 + len(
                SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME
            ):
                item_payload = f.read(i_len)
                prefix = (
                    bytes([len(SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME)])
                    + SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME
                )
                if item_payload.startswith(prefix):
                    if (
                        item_payload == expected_payload
                        and next_offset == container_end
                    ):
                        return False
                    if next_offset == container_end:
                        existing_ssh_item_offset = offset
            offset = next_offset

        append_offset = (
            existing_ssh_item_offset
            if existing_ssh_item_offset is not None
            else container_end
        )
        new_item = encode_bootloader_file_zbi_item(
            SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME, ssh_keys_bytes
        )
        f.seek(append_offset)
        f.write(new_item)
        new_total = append_offset + len(new_item)
        f.truncate(new_total)

        new_c_len = new_total - ZBI_HEADER_STRUCT.size
        new_container_hdr = ZBI_HEADER_STRUCT.pack(
            c_type,
            new_c_len,
            c_extra,
            c_flags,
            r0,
            r1,
            c_magic,
            crc,
        )
        f.seek(0)
        f.write(new_container_hdr)
        f.flush()
        os.fsync(f.fileno())
    return True


def resign_vbmeta_for_zbi(
    fuchsia_root: Path, zbi_path: Path, vbmeta_path: Path
) -> None:
    """Re-sign `vbmeta_path` against `zbi_path` using the board's AVB ATX key."""
    avb_dir = (
        fuchsia_root
        / "third_party"
        / "android"
        / "platform"
        / "external"
        / "avb"
    )
    avbtool = avb_dir / "avbtool.py"
    psk_key = avb_dir / "test" / "data" / "testkey_atx_psk.pem"
    atx_metadata = avb_dir / "test" / "data" / "atx_metadata.bin"
    for req in (avbtool, psk_key, atx_metadata):
        if not req.is_file():
            raise FileNotFoundError(f"Missing AVB signing input: {req}")

    zbi_size = zbi_path.stat().st_size
    # Round partition_size up to 4 KiB plus 1 MiB headroom for AVB max metadata check.
    partition_size = ((zbi_size + 4095) // 4096) * 4096 + (1024 * 1024)
    subprocess.run(
        [
            sys.executable,
            str(avbtool),
            "add_hash_footer",
            "--image",
            str(zbi_path),
            "--partition_name",
            "zircon",
            "--partition_size",
            str(partition_size),
            "--do_not_append_vbmeta_image",
            "--output_vbmeta_image",
            str(vbmeta_path),
            "--key",
            str(psk_key),
            "--algorithm",
            "SHA512_RSA4096",
            "--public_key_metadata",
            str(atx_metadata),
            "--rollback_index",
            "0",
            "--rollback_index_location",
            "0",
        ],
        check=True,
    )


def find_default_ssh_authorized_keys() -> Path | None:
    """Return `~/.ssh/fuchsia_authorized_keys` if it exists."""
    candidate = Path.home() / ".ssh" / "fuchsia_authorized_keys"
    return candidate if candidate.is_file() else None


def inspect_zbi(path: Path) -> ZbiRamdiskInfo:
    """Validate that `path` is a ZBI containing a compressed `STORAGE_RAMDISK`."""
    file_size = path.stat().st_size
    if file_size < ZBI_HEADER_STRUCT.size:
        raise ValueError(
            f"{path}: file too small to be a ZBI ({file_size} bytes)"
        )

    with path.open("rb") as f:
        hdr = f.read(ZBI_HEADER_STRUCT.size)
        (
            c_type,
            c_len,
            c_extra,
            c_flags,
            _r0,
            _r1,
            c_magic,
            _crc,
        ) = ZBI_HEADER_STRUCT.unpack(hdr)
        if (
            c_type != ZBI_TYPE_CONTAINER
            or c_extra != ZBI_CONTAINER_MAGIC
            or c_magic != ZBI_ITEM_MAGIC
            or (c_flags & ZBI_FLAGS_VERSION) == 0
        ):
            raise ValueError(
                f"{path}: invalid ZBI container header "
                f"(type=0x{c_type:08x}, extra=0x{c_extra:08x}, magic=0x{c_magic:08x})"
            )
        container_end = ZBI_HEADER_STRUCT.size + c_len
        if container_end > file_size:
            raise ValueError(
                f"{path}: ZBI container length ({container_end}) exceeds file size ({file_size})"
            )

        offset = ZBI_HEADER_STRUCT.size
        item_count = 0
        ramdisk_comp = None
        ramdisk_uncomp = None
        has_ssh_keys = False

        while offset + ZBI_HEADER_STRUCT.size <= container_end:
            f.seek(offset)
            ihdr = f.read(ZBI_HEADER_STRUCT.size)
            (
                i_type,
                i_len,
                i_extra,
                i_flags,
                _ir0,
                _ir1,
                i_magic,
                _icrc,
            ) = ZBI_HEADER_STRUCT.unpack(ihdr)
            if i_magic != ZBI_ITEM_MAGIC or (i_flags & ZBI_FLAGS_VERSION) == 0:
                raise ValueError(
                    f"{path}: corrupt ZBI item header at offset {offset} "
                    f"(magic=0x{i_magic:08x}, flags=0x{i_flags:08x})"
                )
            item_count += 1
            if i_type == ZBI_TYPE_STORAGE_RAMDISK:
                if (i_flags & ZBI_FLAGS_STORAGE_COMPRESSED) == 0:
                    raise ValueError(
                        f"{path}: ZBI_TYPE_STORAGE_RAMDISK item at offset {offset} "
                        "is uncompressed; fshost requires ZBI_FLAGS_STORAGE_COMPRESSED"
                    )
                ramdisk_comp = i_len
                ramdisk_uncomp = i_extra
            elif i_type == ZBI_TYPE_BOOTLOADER_FILE and i_len > 1 + len(
                SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME
            ):
                prefix = f.read(1 + len(SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME))
                if (
                    prefix
                    == bytes([len(SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME)])
                    + SSH_AUTHORIZED_KEYS_BOOTLOADER_NAME
                ):
                    has_ssh_keys = True
            aligned_len = (i_len + (ZBI_ALIGNMENT - 1)) & ~(ZBI_ALIGNMENT - 1)
            offset += ZBI_HEADER_STRUCT.size + aligned_len

    if ramdisk_comp is None or ramdisk_uncomp is None:
        raise ValueError(
            f"{path}: ZBI does not contain a ZBI_TYPE_STORAGE_RAMDISK item. "
            "Build with `--assembly-override=//local:camellia_live` (netboot_mode = true)."
        )

    return ZbiRamdiskInfo(
        total_zbi_bytes=file_size,
        ramdisk_compressed_bytes=ramdisk_comp,
        ramdisk_uncompressed_bytes=ramdisk_uncomp,
        item_count=item_count,
        has_ssh_authorized_keys=has_ssh_keys,
    )


def verify_vbmeta(path: Path) -> None:
    """Verify `path` begins with a valid AVB0 VBMeta header."""
    size = path.stat().st_size
    if size < 256:
        raise ValueError(f"{path}: VBMeta file too small ({size} bytes)")
    with path.open("rb") as f:
        magic = f.read(4)
    if magic != AVB_MAGIC:
        raise ValueError(
            f"{path}: invalid VBMeta magic {magic!r} (expected b'AVB0')"
        )


def round_up_sector(size: int) -> int:
    """Round `size` up to a non-zero multiple of `SECTOR_SIZE` (512 bytes)."""
    if size <= 0:
        return SECTOR_SIZE
    rem = size % SECTOR_SIZE
    return size if rem == 0 else size + (SECTOR_SIZE - rem)


@dataclass(frozen=True)
class PartitionEntry:
    """A planned GPT partition entry on the live stick."""

    label: str
    type_guid: str
    offset_bytes: int
    size_bytes: int
    source_path: Path | None
    payload_bytes: bytes | None = None

    @property
    def offset_sectors(self) -> int:
        return self.offset_bytes // SECTOR_SIZE

    @property
    def size_sectors(self) -> int:
        return self.size_bytes // SECTOR_SIZE


@dataclass(frozen=True)
class GptPlan:
    """Complete GPT layout plan for the live USB image."""

    partitions: list[PartitionEntry]
    total_bytes: int


def plan_gpt(
    *,
    esp_path: Path,
    zbi_path: Path,
    vbmeta_path: Path,
    esp_size: int | None = None,
    zbi_size: int | None = None,
    vbmeta_size: int | None = None,
) -> GptPlan:
    """Compute the sector-aligned GPT layout for H0b's live USB stick."""
    actual_esp = esp_size if esp_size is not None else esp_path.stat().st_size
    actual_zbi = zbi_size if zbi_size is not None else zbi_path.stat().st_size
    actual_vbmeta = (
        vbmeta_size if vbmeta_size is not None else vbmeta_path.stat().st_size
    )

    part_esp_size = max(FAT32_MIN_SIZE, round_up_sector(actual_esp))
    part_zbi_size = round_up_sector(actual_zbi)
    part_vbmeta_size = max(VBMETA_MIN_SIZE, round_up_sector(actual_vbmeta))
    part_durable_size = round_up_sector(DURABLE_BOOT_SIZE)

    abr_payload = encode_abr_recovery_only().ljust(part_durable_size, b"\x00")

    specs: list[tuple[str, str, int, Path | None, bytes | None]] = [
        ("bootloader", GPT_EFI_SYSTEM_GUID, part_esp_size, esp_path, None),
        ("zircon_r", GPT_ZIRCON_ABR_TYPE_GUID, part_zbi_size, zbi_path, None),
        (
            "vbmeta_r",
            GPT_VBMETA_ABR_TYPE_GUID,
            part_vbmeta_size,
            vbmeta_path,
            None,
        ),
        ("zircon_a", GPT_ZIRCON_ABR_TYPE_GUID, part_zbi_size, zbi_path, None),
        (
            "vbmeta_a",
            GPT_VBMETA_ABR_TYPE_GUID,
            part_vbmeta_size,
            vbmeta_path,
            None,
        ),
        (
            "durable_boot",
            GPT_DURABLE_BOOT_TYPE_GUID,
            part_durable_size,
            None,
            abr_payload,
        ),
    ]

    offset = GPT_SECTORS * SECTOR_SIZE
    entries: list[PartitionEntry] = []
    for label, guid, sz, src, payload in specs:
        entries.append(
            PartitionEntry(
                label=label,
                type_guid=guid,
                offset_bytes=offset,
                size_bytes=sz,
                source_path=src,
                payload_bytes=payload,
            )
        )
        offset += sz

    total_bytes = offset + (GPT_SECTORS * SECTOR_SIZE)
    return GptPlan(partitions=entries, total_bytes=total_bytes)


@dataclass(frozen=True)
class BuildArtifacts:
    """Resolved paths to the three build artifacts needed by `mklive.py`."""

    build_dir: Path
    esp_path: Path
    zbi_path: Path
    vbmeta_path: Path


def resolve_build_artifacts(
    fuchsia_root: Path,
    build_dir_arg: str | None,
) -> BuildArtifacts:
    """Locate `fuchsia.esp.blk`, `fuchsia.zbi`, and `fuchsia.vbmeta` in `build_dir`."""
    if build_dir_arg:
        build_dir = Path(build_dir_arg)
        if not build_dir.is_absolute():
            build_dir = (fuchsia_root / build_dir).resolve()
    else:
        default_live = (fuchsia_root / "out" / "camellia-live").resolve()
        fx_build_dir = fuchsia_root / ".fx-build-dir"
        if (default_live / "product_bundles.json").is_file():
            build_dir = default_live
        elif fx_build_dir.is_file():
            rel = fx_build_dir.read_text(encoding="utf-8").strip()
            build_dir = (fuchsia_root / rel).resolve()
        else:
            build_dir = (fuchsia_root / "out" / "default").resolve()

    if not build_dir.is_dir():
        raise FileNotFoundError(f"Build directory does not exist: {build_dir}")

    pb_index_path = build_dir / "product_bundles.json"
    if not pb_index_path.is_file():
        raise FileNotFoundError(
            f"Missing {pb_index_path}; run `fx build` first."
        )

    bundles = json.loads(pb_index_path.read_text(encoding="utf-8"))
    if not bundles:
        raise ValueError(f"No product bundles listed in {pb_index_path}")

    pb_dir = build_dir / bundles[0]["path"]
    pb_json_path = pb_dir / "product_bundle.json"
    if not pb_json_path.is_file():
        raise FileNotFoundError(
            f"Missing {pb_json_path}; run `fx build` first."
        )

    pb = json.loads(pb_json_path.read_text(encoding="utf-8"))

    esp_path: Path | None = None
    for bpart in pb.get("partitions", {}).get("bootloader_partitions", []):
        img_rel = bpart.get("image")
        if img_rel:
            candidate = pb_dir / img_rel
            if candidate.is_file():
                esp_path = candidate
                break
    if esp_path is None:
        fallback_esp = build_dir / "fuchsia.esp.blk"
        if fallback_esp.is_file():
            esp_path = fallback_esp
        else:
            raise FileNotFoundError(
                f"Could not find fuchsia.esp.blk in {pb_dir} or {build_dir}"
            )

    zbi_path: Path | None = None
    vbmeta_path: Path | None = None
    for entry in pb.get("system_a") or []:
        if entry.get("type") == "zbi" and "path" in entry:
            zbi_path = pb_dir / entry["path"]
        elif entry.get("type") == "vbmeta" and "path" in entry:
            vbmeta_path = pb_dir / entry["path"]

    if zbi_path is None or not zbi_path.is_file():
        raise FileNotFoundError(
            f"Could not find system_a ZBI in {pb_json_path}"
        )
    if vbmeta_path is None or not vbmeta_path.is_file():
        raise FileNotFoundError(
            f"Could not find system_a VBMeta in {pb_json_path}"
        )

    # Safety rule: ZBI and VBMeta must come from the same product bundle directory.
    if zbi_path.parent.resolve() != vbmeta_path.parent.resolve():
        raise ValueError(
            f"ZBI ({zbi_path}) and VBMeta ({vbmeta_path}) are not from the same directory"
        )

    return BuildArtifacts(
        build_dir=build_dir,
        esp_path=esp_path,
        zbi_path=zbi_path,
        vbmeta_path=vbmeta_path,
    )


def find_cgpt(fuchsia_root: Path) -> Path:
    """Locate Fuchsia's prebuilt `cgpt` binary."""
    plat = "linux-x64" if platform.system() == "Linux" else "mac-x64"
    candidate = fuchsia_root / "prebuilt" / "tools" / "cgpt" / plat / "cgpt"
    if candidate.is_file():
        return candidate
    which = shutil.which("cgpt")
    if which:
        return Path(which)
    raise FileNotFoundError(f"Could not find prebuilt cgpt at {candidate}")


def is_device_mounted(
    dev_path: Path,
    mounts_text: str | None = None,
) -> list[str]:
    """Return any `/proc/mounts` lines referencing `dev_path` or its child partitions."""
    real_dev = str(dev_path.resolve())
    prefix_candidates = {str(dev_path), real_dev}
    if mounts_text is None:
        proc_mounts = Path("/proc/mounts")
        if not proc_mounts.is_file():
            return []
        mounts_text = proc_mounts.read_text(encoding="utf-8", errors="replace")

    matches: list[str] = []
    for line in mounts_text.splitlines():
        parts = line.split()
        if not parts:
            continue
        mounted_src = parts[0]
        for prefix in prefix_candidates:
            if mounted_src == prefix or (
                mounted_src.startswith(prefix)
                and mounted_src[len(prefix) :].lstrip("p").isdigit()
            ):
                matches.append(line)
                break
    return matches


def is_removable_usb_block_device(
    dev_path: Path,
    sys_block_root: Path = Path("/sys/block"),
) -> bool:
    """Check via `/sys/block/<name>` whether `dev_path` is a removable USB disk."""
    name = dev_path.resolve().name
    sys_dir = sys_block_root / name
    if not sys_dir.exists():
        return False
    try:
        removable = (sys_dir / "removable").read_text(
            encoding="utf-8"
        ).strip() == "1"
    except OSError:
        removable = False
    try:
        real_sys = str(sys_dir.resolve()).lower()
        is_usb = "usb" in real_sys
    except OSError:
        is_usb = False
    return removable or is_usb


def pretty_size(num_bytes: float) -> str:
    """Format a byte count in human-readable binary units."""
    for unit in ("B", "KiB", "MiB", "GiB"):
        if abs(num_bytes) < 1024.0 or unit == "GiB":
            return f"{num_bytes:.1f} {unit}"
        num_bytes /= 1024.0
    return f"{num_bytes:.1f} GiB"


def write_live_image(
    target_path: Path,
    plan: GptPlan,
    cgpt_bin: Path,
    *,
    is_block_device: bool,
    chunk_size: int = 4 * 1024 * 1024,
) -> None:
    """Write the GPT headers and all partition contents to `target_path`."""
    mode = "r+b" if is_block_device else "wb"
    with target_path.open(mode) as out_f:
        if not is_block_device:
            out_f.truncate(plan.total_bytes)
            out_f.flush()
            os.fsync(out_f.fileno())
        else:
            # Verify the block device is large enough.
            out_f.seek(0, os.SEEK_END)
            dev_size = out_f.tell()
            if dev_size < plan.total_bytes:
                raise ValueError(
                    f"Target device {target_path} is too small "
                    f"({pretty_size(dev_size)} < {pretty_size(plan.total_bytes)})"
                )

        subprocess.run([str(cgpt_bin), "create", str(target_path)], check=True)
        subprocess.run(
            [str(cgpt_bin), "boot", "-p", str(target_path)], check=True
        )

        for part in plan.partitions:
            subprocess.run(
                [
                    str(cgpt_bin),
                    "add",
                    "-b",
                    str(part.offset_sectors),
                    "-s",
                    str(part.size_sectors),
                    "-t",
                    part.type_guid,
                    "-l",
                    part.label,
                    str(target_path),
                ],
                check=True,
            )

        for part in plan.partitions:
            t0 = time.monotonic()
            out_f.seek(part.offset_bytes)
            written = 0
            if part.source_path is not None:
                with part.source_path.open("rb") as src_f:
                    while True:
                        buf = src_f.read(chunk_size)
                        if not buf:
                            break
                        out_f.write(buf)
                        written += len(buf)
            elif part.payload_bytes is not None:
                out_f.write(part.payload_bytes)
                written = len(part.payload_bytes)
            out_f.flush()
            os.fsync(out_f.fileno())
            dt = max(time.monotonic() - t0, 1e-6)
            print(
                f"  wrote {part.label:<13} {pretty_size(written):>10} "
                f"at sector {part.offset_sectors:<10} ({dt:.2f}s, {pretty_size(written / dt)}/s)"
            )


def set_assembly_override_in_args_gn(
    args_gn_text: str, override_label: str
) -> str:
    """Replace or append `product_assembly_overrides_label` in `args.gn` text."""
    lines = args_gn_text.splitlines()
    out_lines: list[str] = []
    replaced = False
    for line in lines:
        if line.strip().startswith("product_assembly_overrides_label"):
            out_lines.append(
                f'product_assembly_overrides_label = "{override_label}"'
            )
            replaced = True
        else:
            out_lines.append(line)
    if not replaced:
        out_lines.append(
            f'product_assembly_overrides_label = "{override_label}"'
        )
    return "\n".join(out_lines) + "\n"


def assemble_live_bundle(fuchsia_root: Path) -> Path:
    """Incrementally build `//src/camellia` + `//local:camellia_live` and sync `out/camellia-live`.

    Temporarily switches `product_assembly_overrides_label = "//local:camellia_live"`
    in the active build directory (e.g. `out/workbench_eng.x64-balanced`), runs
    `fx build`, copies the resulting RAM-disk bundle into `out/camellia-live`, and
    restores the original `args.gn` + standalone assembly.
    """
    fx_bin = fuchsia_root / ".jiri_root" / "bin" / "fx"
    fx_build_dir_file = fuchsia_root / ".fx-build-dir"
    if fx_build_dir_file.is_file():
        rel = fx_build_dir_file.read_text(encoding="utf-8").strip()
        active_build_dir = (fuchsia_root / rel).resolve()
    else:
        active_build_dir = (fuchsia_root / "out" / "default").resolve()

    args_gn_path = active_build_dir / "args.gn"
    if not args_gn_path.is_file():
        raise FileNotFoundError(f"Missing {args_gn_path}; run `fx set` first.")

    orig_args_gn = args_gn_path.read_text(encoding="utf-8")
    live_args_gn = set_assembly_override_in_args_gn(
        orig_args_gn, "//local:camellia_live"
    )
    live_out_dir = fuchsia_root / "out" / "camellia-live"

    try:
        if live_args_gn != orig_args_gn:
            print(
                f"Switching {args_gn_path} to //local:camellia_live for assembly..."
            )
            args_gn_path.write_text(live_args_gn, encoding="utf-8")

        subprocess.run(
            [
                str(fx_bin),
                "build",
                "//src/camellia",
                "//products/workbench:workbench_eng.x64",
                "//src/firmware/gigaboot/cpp:fuchsia",
            ],
            cwd=str(fuchsia_root),
            check=True,
        )

        artifacts = resolve_build_artifacts(fuchsia_root, str(active_build_dir))
        for src in (
            active_build_dir / "product_bundles.json",
            active_build_dir
            / "obj"
            / "products"
            / "workbench"
            / "workbench_eng.x64"
            / "product_bundle"
            / "product_bundle.json",
            artifacts.esp_path,
            artifacts.zbi_path,
            artifacts.vbmeta_path,
        ):
            rel_path = src.resolve().relative_to(active_build_dir.resolve())
            dst = live_out_dir / rel_path
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
        print(f"Synced RAM-disk product bundle to {live_out_dir}")
    finally:
        if live_args_gn != orig_args_gn:
            print(f"Restoring {args_gn_path} and standalone product bundle...")
            args_gn_path.write_text(orig_args_gn, encoding="utf-8")
            subprocess.run(
                [
                    str(fx_bin),
                    "build",
                    "//products/workbench:workbench_eng.x64",
                ],
                cwd=str(fuchsia_root),
                check=True,
            )

    return live_out_dir


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Create a Camellia RAM-disk live USB stick or raw disk image (H0b)."
    )
    parser.add_argument(
        "--assemble",
        action="store_true",
        help="Incrementally rebuild //src/camellia and //local:camellia_live into out/camellia-live before writing.",
    )
    parser.add_argument(
        "--build-dir",
        help="Fuchsia build directory (defaults to out/camellia-live if present, else .fx-build-dir).",
    )
    parser.add_argument(
        "--esp",
        help="Explicit path to fuchsia.esp.blk (overrides --build-dir discovery).",
    )
    parser.add_argument(
        "--zbi",
        help="Explicit path to RAM-disk fuchsia.zbi (overrides --build-dir discovery).",
    )
    parser.add_argument(
        "--vbmeta",
        help="Explicit path to fuchsia.vbmeta (overrides --build-dir discovery).",
    )
    parser.add_argument(
        "--ssh-keys",
        help="Path to ssh authorized_keys file to embed as ssh.authorized_keys (default: ~/.ssh/fuchsia_authorized_keys if present).",
    )
    parser.add_argument(
        "--no-ssh-keys",
        action="store_true",
        help="Do not inject ssh.authorized_keys into the ZBI.",
    )
    parser.add_argument(
        "-o",
        "--output",
        help="Write a new disk image file at this path instead of flashing a USB block device.",
    )
    parser.add_argument(
        "-f",
        "--force",
        action="store_true",
        help="Overwrite an existing output file, or allow writing to a non-USB block device.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate inputs and print the GPT partition plan without writing anything.",
    )
    parser.add_argument(
        "device",
        nargs="?",
        help="Target USB block device path (e.g. /dev/sdX) when -o is not used.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if bool(args.output) == bool(args.device) and not args.dry_run:
        parser.error(
            "Specify exactly one of `-o IMAGE_FILE` or `DEVICE` (e.g. /dev/sdX)."
        )

    fuchsia_root = Path(__file__).resolve().parents[3]

    try:
        build_dir_arg = args.build_dir
        if args.assemble:
            live_dir = assemble_live_bundle(fuchsia_root)
            if not build_dir_arg:
                build_dir_arg = str(live_dir)

        if args.esp or args.zbi or args.vbmeta:
            if not (args.esp and args.zbi and args.vbmeta):
                raise ValueError(
                    "When overriding artifact paths, --esp, --zbi, and --vbmeta must all be given."
                )
            esp_path = Path(args.esp).resolve()
            zbi_path = Path(args.zbi).resolve()
            vbmeta_path = Path(args.vbmeta).resolve()
            build_dir_display = zbi_path.parent
        else:
            artifacts = resolve_build_artifacts(fuchsia_root, build_dir_arg)
            esp_path = artifacts.esp_path
            zbi_path = artifacts.zbi_path
            vbmeta_path = artifacts.vbmeta_path
            build_dir_display = artifacts.build_dir

        ssh_keys_path: Path | None = None
        if not args.no_ssh_keys:
            if args.ssh_keys:
                ssh_keys_path = Path(args.ssh_keys).expanduser().resolve()
                if not ssh_keys_path.is_file():
                    raise FileNotFoundError(
                        f"SSH authorized_keys file not found: {ssh_keys_path}"
                    )
            elif not (args.esp or args.zbi or args.vbmeta):
                ssh_keys_path = find_default_ssh_authorized_keys()

        if ssh_keys_path is not None and not args.dry_run:
            ssh_keys_bytes = ssh_keys_path.read_bytes()
            if inject_ssh_authorized_keys_into_zbi(zbi_path, ssh_keys_bytes):
                print(
                    f"Injected {ssh_keys_path} as ZBI_TYPE_BOOTLOADER_FILE ('ssh.authorized_keys') "
                    f"into {zbi_path} and re-signing {vbmeta_path}..."
                )
                resign_vbmeta_for_zbi(fuchsia_root, zbi_path, vbmeta_path)

        zbi_info = inspect_zbi(zbi_path)
        verify_vbmeta(vbmeta_path)
        plan = plan_gpt(
            esp_path=esp_path,
            zbi_path=zbi_path,
            vbmeta_path=vbmeta_path,
        )
        cgpt_bin = find_cgpt(fuchsia_root)
    except (
        FileNotFoundError,
        ValueError,
        subprocess.CalledProcessError,
    ) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    print(f"Build directory : {build_dir_display}")
    print(
        f"ESP image       : {esp_path} ({pretty_size(esp_path.stat().st_size)})"
    )
    print(
        f"ZBI image       : {zbi_path} ({pretty_size(zbi_info.total_zbi_bytes)}, "
        f"STORAGE_RAMDISK {pretty_size(zbi_info.ramdisk_compressed_bytes)} compressed -> "
        f"{pretty_size(zbi_info.ramdisk_uncompressed_bytes)} logical Fxfs, "
        f"ssh.authorized_keys={'yes' if zbi_info.has_ssh_authorized_keys else 'no'})"
    )
    print(
        f"VBMeta image    : {vbmeta_path} ({pretty_size(vbmeta_path.stat().st_size)})"
    )
    print(f"Planned GPT     : {pretty_size(plan.total_bytes)} total")
    for idx, p in enumerate(plan.partitions, start=1):
        print(
            f"  #{idx} {p.label:<13} offset={p.offset_sectors:>10}s "
            f"size={pretty_size(p.size_bytes):>10} type={p.type_guid}"
        )

    if args.dry_run:
        return 0

    if args.output:
        target = Path(args.output)
        if target.exists() and not args.force:
            print(
                f"ERROR: Output file {target} already exists (use -f/--force to overwrite).",
                file=sys.stderr,
            )
            return 1
        target.parent.mkdir(parents=True, exist_ok=True)
        print(f"Writing live image file: {target}")
        write_live_image(target, plan, cgpt_bin, is_block_device=False)
        print(
            f"Created live USB image: {target} ({pretty_size(plan.total_bytes)})"
        )
        return 0

    dev_target = Path(args.device)
    if not dev_target.exists():
        print(f"ERROR: Device {dev_target} does not exist.", file=sys.stderr)
        return 1

    st_mode = dev_target.stat().st_mode
    if not stat.S_ISBLK(st_mode):
        print(
            f"ERROR: {dev_target} is not a block device (use `-o {dev_target}` to write a regular file).",
            file=sys.stderr,
        )
        return 1

    mounted = is_device_mounted(dev_target)
    if mounted:
        print(
            f"ERROR: {dev_target} has mounted partition(s); unmount first:\n  "
            + "\n  ".join(mounted),
            file=sys.stderr,
        )
        return 1

    if not is_removable_usb_block_device(dev_target) and not args.force:
        print(
            f"ERROR: {dev_target} does not appear to be a removable USB disk "
            "(use -f/--force to override).",
            file=sys.stderr,
        )
        return 1

    print(f"Flashing live image to USB device: {dev_target}")
    write_live_image(dev_target, plan, cgpt_bin, is_block_device=True)
    print(f"Successfully wrote Camellia live USB to {dev_target}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
