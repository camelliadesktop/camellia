#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""camellia-data: the live Fuchsia disk on the stick's data partition (H0d B3).

Run as root by camellia-data.service at every boot, after systemd-repart has
grown camellia-data to fill the stick and before the session starts
(documentation/h0d_appliance_live_image.md section 7.2, decisions 1 and 8):

1. grows the partition's ext4 to the partition (online; a no-op after the
   first boot);
2. on the first boot, copies the pristine Fuchsia disk from the root
   partition (under a temporary name, renamed when complete, so an
   interrupted copy is redone) and hands it to the `camellia` user, who runs
   the emulator. Later boots keep it: accounts and files live in it.

When the partition is too small for the disk (an image written to a stick no
larger than itself), nothing is copied and the launcher boots the pristine
disk with its writes in RAM, as before B3. Nor is anything copied when the
boot menu's Try Camellia was chosen (`camellia.mode=try`, B4): nothing of
that session reaches the stick.
"""

import os
import pwd
import shutil
import subprocess
import sys
import time

PRISTINE_DIR = "/opt/camellia/fuchsia"
DATA = "/var/lib/camellia"
LIVE_DIR = os.path.join(DATA, "fuchsia")
DISK = "disk.qcow2"
GROWFS = "/usr/lib/systemd/systemd-growfs"
USER = "camellia"
# Room the guest's first writes need beyond the copy (the qcow2 grows as the
# guest writes; 20 GB is its ceiling).
MARGIN_BYTES = 1 << 30


# -- pure (host-tested in appliance/test_camellia_data.py) -------------------


def plan(live_exists, free_bytes, disk_bytes, trying=False):
    """What to do: "keep" (the live disk is there), "try" (Try Camellia: leave
    it alone), "copy", or "too-small"."""
    if live_exists:
        return "keep"
    if trying:
        return "try"
    if free_bytes < disk_bytes + MARGIN_BYTES:
        return "too-small"
    return "copy"


def progress_line(done, total, elapsed_s):
    """The first boot's progress on the screen: the percentage copied and,
    once a few seconds have given a rate, the time left."""
    percent = 100 * done // total if total else 100
    line = f"first boot: preparing Camellia, {percent}%"
    if done and elapsed_s >= 5 and done < total:
        left = elapsed_s * (total - done) / done
        if left >= 90:
            line += f" (about {round(left / 60)} min left)"
        else:
            line += f" (about {max(10, round(left, -1)):.0f} s left)"
    return line


def gib(n):
    return f"{n / (1 << 30):.1f} GB"


# -- side effects ---------------------------------------------------------------


def log(message):
    """To the journal (stdout) and to the screen: journald copies the journal
    only to a serial port (TTYPath=/dev/ttyS0, the tests'), which a laptop does
    not have (B7: the first boot's copy showed nothing)."""
    line = f"camellia-data: {message}"
    print(line, flush=True)
    try:
        with open("/dev/console", "w", encoding="utf-8") as console:
            console.write(line + "\r\n")
    except OSError:
        pass


def read(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    except OSError:
        return "unknown"


# B7: the copy is flushed every so often, so the progress counts what is on
# the stick (a slow stick takes minutes; unflushed, the copy would show 100%
# at once and then wait in the final fsync), and shown every PROGRESS_STEP.
COPY_CHUNK = 16 << 20
SYNC_EVERY = 64 << 20
PROGRESS_STEP = 5


def copy_disk(user):
    os.makedirs(LIVE_DIR, exist_ok=True)
    partial = os.path.join(LIVE_DIR, DISK + ".partial")
    source = os.path.join(PRISTINE_DIR, DISK)
    total = os.path.getsize(source)
    start = time.monotonic()
    shown = -PROGRESS_STEP
    done = unsynced = 0
    with open(source, "rb") as src, open(partial, "wb") as dst:
        while chunk := src.read(COPY_CHUNK):
            dst.write(chunk)
            done += len(chunk)
            unsynced += len(chunk)
            if unsynced >= SYNC_EVERY:
                dst.flush()
                os.fdatasync(dst.fileno())
                unsynced = 0
                percent = 100 * done // total
                if percent >= shown + PROGRESS_STEP:
                    shown = percent - percent % PROGRESS_STEP
                    log(progress_line(done, total, time.monotonic() - start))
        dst.flush()
        os.fsync(dst.fileno())
    shutil.copy(
        os.path.join(PRISTINE_DIR, "VERSION"),
        os.path.join(LIVE_DIR, "VERSION"),
    )
    for path in (LIVE_DIR, partial, os.path.join(LIVE_DIR, "VERSION")):
        os.chown(path, user.pw_uid, user.pw_gid)
    os.rename(partial, os.path.join(LIVE_DIR, DISK))
    fd = os.open(LIVE_DIR, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def main():
    if not os.path.ismount(DATA):
        log(f"{DATA} is not mounted: nothing will be saved")
        return 0
    grown = subprocess.run(
        [GROWFS, DATA], capture_output=True, text=True, check=False
    )
    if grown.returncode != 0:
        log(f"growing the file system failed: {grown.stderr.strip()}")
    stat = os.statvfs(DATA)
    size = stat.f_blocks * stat.f_frsize
    free = stat.f_bavail * stat.f_frsize
    disk_bytes = os.path.getsize(os.path.join(PRISTINE_DIR, DISK))
    live = os.path.join(LIVE_DIR, DISK)
    trying = "camellia.mode=try" in read("/proc/cmdline").split()
    action = plan(os.path.exists(live), free, disk_bytes, trying)
    log(f"{DATA}: {gib(size)}, {gib(free)} free")
    if action == "keep":
        log(
            f"live disk present (version {read(os.path.join(LIVE_DIR, 'VERSION'))}"
            f", image {read(os.path.join(PRISTINE_DIR, 'VERSION'))})"
        )
    elif action == "try":
        log("Try Camellia: no live disk made")
    elif action == "too-small":
        log(
            f"too small for the Fuchsia disk ({gib(disk_bytes)} and "
            f"{gib(MARGIN_BYTES)} to grow): nothing will be saved"
        )
    else:
        log(f"first boot: copying the Fuchsia disk ({gib(disk_bytes)})")
        copy_disk(pwd.getpwnam(USER))
        log("live disk ready")
    return 0


if __name__ == "__main__":
    sys.exit(main())
