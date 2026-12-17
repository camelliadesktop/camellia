#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Builds the Camellia appliance image (H0d B1).

One command, from the current build: `camellia-appliance-<version>.img`, a
raw GPT disk that boots any UEFI x86-64 machine with Secure Boot on (Debian's
signed shim, GRUB and kernel) into Debian, carrying AEMU and the Fuchsia disk.
Design: documentation/h0d_appliance_live_image.md section 7.

Steps:
  1. stage the UEFI Fuchsia disk through `ffx emu start --uefi --stage`, in a
     private instance directory, exactly as A7 booted it;
  2. in the builder container (appliance/Containerfile, built on first use):
     convert the disk to a compact qcow2, build the host Vulkan layer
     (tools/aemu_host_layer), then run mkosi with appliance/mkosi (B2: the
     session and the launcher) and the payload (AEMU, the Fuchsia disk, OVMF,
     the layer, SOURCES.md) as extra trees;
  3. write the boot menu onto the image's ESP;
  4. with --boot-test or --session-test, test the image in QEMU
     (vm_tests.py).

Needs only podman and the Fuchsia build (`fx build` with
camellia_standalone). Usage:

  build_appliance.py [--boot-test | --session-test] [--boot-test-only IMAGE]
                     [--keep-work]
"""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
FUCHSIA_DIR = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
CAMELLIA_DIR = os.path.join(FUCHSIA_DIR, "src", "camellia")
CONTAINERFILE = os.path.join(HERE, "Containerfile")
LAYER_SRC = os.path.join(CAMELLIA_DIR, "tools", "aemu_host_layer")
VULKAN_HEADERS = os.path.join(
    FUCHSIA_DIR, "third_party", "Vulkan-Headers", "src", "include"
)
AEMU_DIR = os.path.join(
    FUCHSIA_DIR,
    "prebuilt",
    "third_party",
    "android",
    "aemu",
    "release",
    "linux-x64",
)
OVMF_DIR = os.path.join(
    FUCHSIA_DIR, "prebuilt", "third_party", "edk2", "qemu-x64"
)
AVB_DIR = os.path.join(
    FUCHSIA_DIR,
    "third_party",
    "android",
    "platform",
    "external",
    "avb",
    "test",
    "data",
)
DEVICE_SPEC = os.path.join(FUCHSIA_DIR, "local", "camellia_emu_large.json")
WORK_DIR = os.path.join(FUCHSIA_DIR, "out", "camellia_appliance")
# Developer mode's ssh to the Debian side (B4) takes the operator's Fuchsia
# key: the eng build's guest already trusts it.
SSH_PUBLIC_KEYS = os.path.expanduser("~/.ssh/fuchsia_authorized_keys")
SSH_PRIVATE_KEY = os.path.expanduser("~/.ssh/fuchsia_ed25519")

# Where the payload lands in the image (decision 1: on the root partition).
PAYLOAD_ROOT = "/opt/camellia"

LAYER_LIBRARY = "libVkLayer_camellia_aemu_host.so"


# -- pure (host-tested in test_build_appliance.py) ---------------------------


def image_version(commit, dirty):
    """The image's version: the Camellia commit, `-dirty` if uncommitted."""
    return commit[:12] + ("-dirty" if dirty else "")


# A distributable image's name ends in this (--distributable).
DISTRIBUTABLE_SUFFIX = "-dist"


def image_name(version, distributable=False):
    suffix = DISTRIBUTABLE_SUFFIX if distributable else ""
    return f"camellia-appliance-{version}{suffix}.img"


def is_distributable(image):
    """Whether `image` was built with --distributable, by its name."""
    return os.path.basename(image).endswith(DISTRIBUTABLE_SUFFIX + ".img")


def builder_image(containerfile):
    """The builder's tag: a change to the Containerfile makes a new builder."""
    digest = hashlib.sha256(containerfile.encode()).hexdigest()[:12]
    return f"localhost/camellia-appliance-builder:{digest}"


def layer_build_command(source, headers, output):
    """gcc for the host Vulkan layer, as run_femu_gpu_host.sh builds it."""
    return [
        "gcc",
        "-shared",
        "-fPIC",
        "-O2",
        "-g",
        "-std=c11",
        "-D_GNU_SOURCE",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-fvisibility=hidden",
        "-I",
        headers,
        "-o",
        output,
        source,
        "-lpthread",
    ]


def layer_manifest(library_path):
    """The layer's Vulkan manifest, naming the library where the image has it."""
    return {
        "file_format_version": "1.0.0",
        "layer": {
            "name": "VK_LAYER_CAMELLIA_aemu_host",
            "type": "INSTANCE",
            "library_path": library_path,
            "api_version": "1.3.0",
            "implementation_version": "1",
            "description": "Camellia H0d: hide write-combined memory and "
            "protectedMemory from AEMU",
        },
    }


def stage_command(instance_dir, authorized_keys=None):
    """`ffx emu start --stage` for the UEFI boot, into a private directory.

    ffx writes an `authorized_keys` file into the disk's boot image (as
    `data/ssh/authorized_keys`): by default the builder's own
    (`~/.ssh/fuchsia_authorized_keys`). `authorized_keys` names another
    file, an empty one for a distributable image, so that no one can ssh
    into its Fuchsia."""
    keys = (
        []
        if authorized_keys is None
        else ["--config", f"ssh.pub={authorized_keys}"]
    )
    return [
        "ffx",
        "--config",
        f"emu.instance_dir={instance_dir}",
        *keys,
        "emu",
        "start",
        "--engine",
        "femu",
        "--uefi",
        "--stage",
        "--device",
        DEVICE_SPEC,
        "--vbmeta-key",
        os.path.join(AVB_DIR, "testkey_atx_psk.pem"),
        "--vbmeta-key-metadata",
        os.path.join(AVB_DIR, "atx_metadata.bin"),
    ]


def mkosi_command(version):
    """mkosi's build, as run in the container (paths are the container's)."""
    return [
        "mkosi",
        "--directory",
        "/config",
        "--output-dir",
        "/work/output",
        "--workspace-dir",
        "/work/workspace",
        "--cache-dir",
        "/work/cache",
        "--image-version",
        version,
        "--extra-tree",
        f"/aemu:{PAYLOAD_ROOT}/aemu",
        "--extra-tree",
        f"/work/payload/fuchsia:{PAYLOAD_ROOT}/fuchsia",
        "--extra-tree",
        f"/work/payload/layer:{PAYLOAD_ROOT}/layer",
        "--extra-tree",
        "/work/payload/efi:/efi",
        "--extra-tree",
        "/work/payload/system:/",
        "--force",
        "build",
    ]


BOOT_ENTRIES = (
    ("Camellia", ""),
    ("Try Camellia (Camellia saves nothing)", " camellia.mode=try"),
    ("Developer mode", " camellia.mode=developer"),
)
BOOT_MENU_TIMEOUT_S = 3
# Added to the kernel's command line when GRUB finds a serial port: the
# kernel's console there, and journald's copy of the journal (to TTYPath,
# ttyS0; journald.conf.d/camellia.conf), where the QEMU tests read the
# launcher. A machine without one (a laptop) gets neither: a console on a
# missing port stalls every message.
SERIAL_CONSOLE = "console=ttyS0,115200 systemd.journald.forward_to_console=1"


def developer_payload(distributable, have_keys):
    """What /usr/lib/camellia gets for Developer mode: the marker the launcher
    and the Developer mode units require, and the operator's ssh key for the
    Debian side; nothing in a distributable image."""
    if distributable:
        return []
    return ["developer-image"] + (["authorized_keys"] if have_keys else [])


def boot_entries(distributable):
    """The menu's entries: a distributable image has no Developer mode."""
    return [
        e for e in BOOT_ENTRIES if not (distributable and "developer" in e[1])
    ]


def boot_menu(mkosi_grub_cfg, distributable=False):
    """The boot menu (decision 13, B4) from the GRUB config mkosi writes (one
    entry, no timeout): Camellia, Try Camellia and Developer mode, the last
    two marked on the kernel command line, shown for a few seconds on the
    screen and, when there is one, the serial console. A distributable
    image's has no Developer mode."""
    linux = initrd = None
    for line in mkosi_grub_cfg.splitlines():
        stripped = line.strip()
        if stripped.startswith("linux "):
            linux = stripped
        elif stripped.startswith("initrd "):
            initrd = stripped
    if linux is None or initrd is None:
        raise ValueError("no linux and initrd lines in mkosi's grub.cfg")
    out = [
        "# The Camellia appliance's boot menu, written by build_appliance.py.",
        "set default=0",
        f"set timeout={BOOT_MENU_TIMEOUT_S}",
        "set timeout_style=menu",
        # The serial console only where GRUB finds a port (it probes the
        # UART): the kernel's console on a missing ttyS0 stalls the boot.
        "set camellia_serial=",
        "if serial --unit=0 --speed=115200; then",
        "    terminal_input --append serial",
        "    terminal_output --append serial",
        f'    set camellia_serial="{SERIAL_CONSOLE}"',
        "fi",
        "export camellia_serial",
    ]
    for title, args in boot_entries(distributable):
        out += [
            f'menuentry "{title}" {{',
            f"    {linux}{args} ${{camellia_serial}}",
            f"    {initrd}",
            "}",
        ]
    return "\n".join(out) + "\n"


def esp_offset(sfdisk_json):
    """The ESP's byte offset in the image, from `sfdisk -J`."""
    table = json.loads(sfdisk_json)["partitiontable"]
    sector = table.get("sectorsize", 512)
    for partition in table["partitions"]:
        if partition["type"].upper() == "C12A7328-F81F-11D2-BA4B-00A0C93EC93B":
            return partition["start"] * sector
    raise ValueError("no ESP in the image")


def sources_md(version, aemu_revision):
    """SOURCES.md for the ESP (decision 15)."""
    return f"""# Camellia appliance {version}

Built from the Camellia tree at commit {version} on a Fuchsia F33 checkout.

- Debian trixie packages: sources at https://sources.debian.org/ (each
  package's version is in the image's /var/lib/dpkg/status).
- Android Emulator (AEMU) {aemu_revision}, Apache-2.0, and its QEMU fork,
  GPL-2.0: https://android.googlesource.com/platform/external/qemu/ (branch
  emu-35-4-release).
- EDK2 OVMF (BSD-2-Clause-Patent): https://github.com/tianocore/edk2.
- Fuchsia (BSD-style and others): https://fuchsia.googlesource.com/fuchsia.
- Camellia, its libcosmic-based apps (MPL-2.0, GPL-3.0 for the COSMIC apps):
  https://camelliadesktop.org/.
"""


def aemu_revision(source_properties):
    """`Pkg.Revision` from AEMU's source.properties, or "unknown"."""
    for line in source_properties.splitlines():
        key, _, value = line.partition("=")
        if key.strip() == "Pkg.Revision":
            return value.strip()
    return "unknown"


# -- side effects -------------------------------------------------------------


def run(cmd, **kwargs):
    print("+ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, check=True, **kwargs)


def git_state():
    commit = subprocess.run(
        ["git", "-C", CAMELLIA_DIR, "rev-parse", "HEAD"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    dirty = bool(
        subprocess.run(
            ["git", "-C", CAMELLIA_DIR, "status", "--porcelain"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
    )
    return commit, dirty


def ensure_builder():
    """Builds the builder if this Containerfile has none; returns its tag."""
    with open(CONTAINERFILE, encoding="utf-8") as f:
        tag = builder_image(f.read())
    have = (
        subprocess.run(
            ["podman", "image", "exists", tag], check=False
        ).returncode
        == 0
    )
    if not have:
        run(["podman", "build", "-t", tag, "-f", CONTAINERFILE, HERE])
    return tag


def stage_fuchsia_disk(work, distributable=False):
    """Stages the UEFI disk and collects what the guest boots from. A
    distributable image's Fuchsia trusts no ssh key: it is staged with an
    empty authorized_keys, not the builder's."""
    instance_dir = os.path.join(work, "emu")
    shutil.rmtree(instance_dir, ignore_errors=True)
    os.makedirs(instance_dir)
    authorized_keys = None
    if distributable:
        authorized_keys = os.path.join(work, "empty_authorized_keys")
        open(authorized_keys, "w", encoding="utf-8").close()
    run(stage_command(instance_dir, authorized_keys), cwd=FUCHSIA_DIR)
    # ffx writes a public key into the file only when it has to make the
    # builder a key pair (no ssh.priv yet): never ship that.
    if authorized_keys is not None and os.path.getsize(authorized_keys):
        sys.exit(
            "distributable: ffx put a key into the empty authorized_keys "
            "(it made a new key pair); run `ffx config check-ssh-keys` once "
            "and build again"
        )
    instances = [
        d
        for d in os.listdir(instance_dir)
        if os.path.isfile(os.path.join(instance_dir, d, "gpt_disk.img"))
    ]
    if len(instances) != 1:
        sys.exit(
            f"expected one staged instance in {instance_dir}, found {instances}"
        )
    staged = os.path.join(instance_dir, instances[0])

    fuchsia = os.path.join(work, "payload", "fuchsia")
    shutil.rmtree(fuchsia, ignore_errors=True)
    os.makedirs(fuchsia)
    for name in ("OVMF_CODE.fd", "OVMF_VARS.fd"):
        shutil.copy(os.path.join(OVMF_DIR, name), os.path.join(fuchsia, name))
    # AEMU's launch, for B2's launcher (decision 6).
    shutil.copy(
        os.path.join(staged, "engine.json"),
        os.path.join(fuchsia, "engine.json"),
    )
    return staged


def build_image(builder, work, staged, version, distributable):
    efi = os.path.join(work, "payload", "efi")
    os.makedirs(efi, exist_ok=True)
    layer = os.path.join(work, "payload", "layer")
    shutil.rmtree(layer, ignore_errors=True)
    os.makedirs(layer)
    with open(
        os.path.join(layer, "VkLayer_camellia_aemu_host.json"),
        "w",
        encoding="utf-8",
    ) as f:
        json.dump(
            layer_manifest(f"{PAYLOAD_ROOT}/layer/{LAYER_LIBRARY}"), f, indent=2
        )
    with open(
        os.path.join(AEMU_DIR, "source.properties"), encoding="utf-8"
    ) as f:
        revision = aemu_revision(f.read())
    with open(os.path.join(efi, "SOURCES.md"), "w", encoding="utf-8") as f:
        f.write(sources_md(version, revision))
    with open(
        os.path.join(work, "payload", "fuchsia", "VERSION"),
        "w",
        encoding="utf-8",
    ) as f:
        f.write(version + "\n")
    system = os.path.join(work, "payload", "system")
    shutil.rmtree(system, ignore_errors=True)
    camellia = os.path.join(system, "usr", "lib", "camellia")
    os.makedirs(camellia)
    have_keys = os.path.isfile(SSH_PUBLIC_KEYS)
    for name in developer_payload(distributable, have_keys):
        target = os.path.join(camellia, name)
        if name == "authorized_keys":
            shutil.copy(SSH_PUBLIC_KEYS, target)
        else:
            with open(target, "w", encoding="utf-8") as f:
                f.write("Developer mode is allowed in this image.\n")
    if distributable:
        print(
            "distributable: no Developer mode, no operator ssh key on the "
            "Debian side",
            flush=True,
        )
    elif not have_keys:
        print(
            f"warning: no {SSH_PUBLIC_KEYS}: Developer mode's ssh to the "
            "Debian side will take no key",
            flush=True,
        )

    convert = (
        "qemu-img convert -p -O qcow2 /staged/gpt_disk.img "
        "/work/payload/fuchsia/disk.qcow2"
    )
    layer_build = " ".join(
        layer_build_command(
            "/layer-src/aemu_host_layer.c",
            "/vulkan-headers",
            f"/work/payload/layer/{LAYER_LIBRARY}",
        )
    )
    script = " && ".join(
        [convert, layer_build, " ".join(mkosi_command(version))]
    )
    run(
        [
            "podman",
            "run",
            "--rm",
            "--privileged",
            "-v",
            f"{work}:/work",
            "-v",
            f"{staged}:/staged:ro",
            "-v",
            f"{AEMU_DIR}:/aemu:ro",
            "-v",
            f"{os.path.join(HERE, 'mkosi')}:/config:ro",
            "-v",
            f"{LAYER_SRC}:/layer-src:ro",
            "-v",
            f"{VULKAN_HEADERS}:/vulkan-headers:ro",
            builder,
            "sh",
            "-c",
            script,
        ]
    )
    raw = os.path.join(work, "output", f"camellia-appliance_{version}.raw")
    image = os.path.join(work, image_name(version, distributable))
    os.replace(raw, image)
    install_boot_menu(builder, image, distributable)
    return image


def install_boot_menu(builder, image, distributable):
    """Replaces mkosi's grub.cfg on the image's ESP with the boot menu."""
    directory, name = os.path.split(image)

    def in_builder(script, **kwargs):
        return subprocess.run(
            [
                "podman",
                "run",
                "--rm",
                "-v",
                f"{directory}:/i",
                builder,
                "sh",
                "-c",
                "export MTOOLS_SKIP_CHECK=1; " + script,
            ],
            check=True,
            capture_output=True,
            text=True,
            **kwargs,
        ).stdout

    offset = esp_offset(in_builder(f"sfdisk -J /i/{name}"))
    esp = f"/i/{name}@@{offset}"
    menu = boot_menu(
        in_builder(f"mtype -i {esp} ::/grub/grub.cfg"), distributable
    )
    with open(os.path.join(directory, "grub.cfg"), "w", encoding="utf-8") as f:
        f.write(menu)
    in_builder(f"mcopy -o -i {esp} /i/grub.cfg ::/grub/grub.cfg")
    os.remove(os.path.join(directory, "grub.cfg"))
    entries = boot_entries(distributable)
    print("boot menu installed: " + ", ".join(t for t, _ in entries))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--boot-test",
        action="store_true",
        help="boot the new image with Secure Boot enforced",
    )
    parser.add_argument(
        "--session-test",
        action="store_true",
        help="boot-test, then check the launcher starts Camellia (slow)",
    )
    parser.add_argument(
        "--boot-test-only",
        metavar="IMAGE",
        help="only boot-test an existing image",
    )
    parser.add_argument(
        "--distributable",
        action="store_true",
        help="an image to hand out: no Developer mode, no operator ssh key",
    )
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="keep the staged emulator instance",
    )
    args = parser.parse_args()

    import vm_tests  # noqa: PLC0415 (it imports this module)

    boot_test, session_test = vm_tests.boot_test, vm_tests.session_test
    if shutil.which("podman") is None:
        sys.exit("podman is required")
    builder = ensure_builder()
    if args.boot_test_only:
        test = session_test if args.session_test else boot_test
        sys.exit(0 if test(builder, args.boot_test_only) else 1)

    commit, dirty = git_state()
    version = image_version(commit, dirty)
    os.makedirs(WORK_DIR, exist_ok=True)
    staged = stage_fuchsia_disk(WORK_DIR, args.distributable)
    image = build_image(builder, WORK_DIR, staged, version, args.distributable)
    if not args.keep_work:
        shutil.rmtree(os.path.join(WORK_DIR, "emu"), ignore_errors=True)
    size = os.path.getsize(image)
    print(f"built {image} ({size / 2**30:.2f} GiB)")
    if args.session_test and not session_test(builder, image):
        sys.exit(1)
    if (
        args.boot_test
        and not args.session_test
        and not boot_test(builder, image)
    ):
        sys.exit(1)


if __name__ == "__main__":
    main()
