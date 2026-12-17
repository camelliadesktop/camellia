#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""The appliance image's QEMU tests (H0d B1-B6), run by build_appliance.py.

--boot-test: the image in QEMU with Debian's OVMF and Secure Boot enforced;
the serial console must show Secure Boot and a login.

--session-test: four boots on a disk larger than the image (nested KVM,
SwiftShader), driven over the outer QEMU's QMP (keys, a tablet, the network
cable, screenshots) and Developer mode's ssh:
  1. camellia-data grows and takes the Fuchsia disk; online with no prompt;
     Camellia fills the screen; an account is created; the power key and
     Camellia's "Shut Down" power the machine off;
  2. the live disk is kept and the account logs in;
  3. Try Camellia with the cable out: the console asks for a network, finds
     it once the cable is back, and boots the pristine disk with no ssh;
  4. Developer mode: ssh to the Debian side and, through AEMU, Fuchsia's;
     the audio and power policy; the launcher quits the emulator cleanly on
     SIGTERM.
Screenshots and serial logs go next to the image (`<image>.session/`).
"""

import json
import os
import re
import shutil
import socket
import subprocess
import threading
import time

from build_appliance import FUCHSIA_DIR, SSH_PRIVATE_KEY, is_distributable

# The boot test's verdict reads the serial console (the boot menu adds
# console=ttyS0 when GRUB finds a serial port, as QEMU's).
SECURE_BOOT_LINE = re.compile(r"secureboot: Secure boot enabled")
# The kernel's banner. AEMU maps the host GPU's memory into the guest, which
# KVM refuses before Linux 6.13 (section 7.2, decision 3): the image takes its
# kernel from trixie-backports (mkosi/mkosi.sandbox).
KERNEL_LINE = re.compile(r"Linux version (\d+)\.(\d+)")
MIN_KERNEL = (6, 13)
# The prompt may be followed on its line by a kernel or journal message.
# A forwarded journal line can split the prompt: "camellia[ 7.0] ..." then
# " login: [ 7.0] ..." (B7: the faster boot).
LOGIN_LINE = re.compile(r"^(?:\S+)? login:(?: |$)", re.MULTILINE)
BOOT_TEST_TIMEOUT_S = 300
# The session test (B2) reads the launcher's journal, forwarded to the serial
# console.
LAUNCHER_LINE = re.compile(r"camellia-launch: emulator started .*QMP connected")
POWER_KEY_LINE = re.compile(r"camellia-launch: power key: sent to the guest")
DATA_COPIED_LINE = re.compile(r"camellia-data: live disk ready")
DATA_KEPT_LINE = re.compile(r"camellia-data: live disk present")
LIVE_BOOT_LINE = re.compile(r"camellia-launch: booting the live disk")
WINDOW_LINE = re.compile(r"camellia-launch: window placed .*mouse captured")
GUEST_OFF_LINE = re.compile(r"camellia-launch: guest powered off")
# GRUB's menu: every image has Try Camellia; only an operator's has
# Developer mode (nothing else prints it capitalised).
MENU_LINE = re.compile(r"Try Camellia \(")
DEVELOPER_ENTRY_LINE = re.compile(r"Developer mode")
# The prompt logs with `logger -t`: the journal may add the process id, and
# colour the message on the console.
_NETWORK = r"camellia-network(?:\[\d+\])?: (?:\x1b\[[0-9;]*m)?"
ONLINE_LINE = re.compile(_NETWORK + r"online(?:\x1b\[[0-9;]*m)?\r?$", re.M)
NETWORK_PROMPT_LINE = re.compile(_NETWORK + r"no network: asking")
ONLINE_AFTER_PROMPT_LINE = re.compile(_NETWORK + r"online after the prompt")
TRY_LINE = re.compile(
    r"camellia-launch: Try Camellia: booting the pristine disk"
)
DEVELOPER_LINE = re.compile(r"camellia-launch: developer mode: the guest's ssh")
# Developer mode's ports, forwarded from the session test's machine to the
# workstation's loopback: the Debian side's sshd and the guest's (8022).
TEST_DEBIAN_SSH_PORT = 28122
TEST_FUCHSIA_SSH_PORT = 28022
HOST_OFF_LINE = re.compile(r"reboot: Power down")
SESSION_TIMEOUT_S = 600
# How long the nested guest is given to reach the greeter.
SESSION_SETTLE_S = 300
# The session test's disk: larger than the image, so camellia-data grows.
SESSION_DISK_SIZE = "16G"
# The session test's account and the outer machine's screen (QEMU's virtio
# GPU) on which the positions below were measured.
TEST_ACCOUNT = "Tester"
TEST_PASSPHRASE = "correct horse battery"
TEST_SCREEN = (1280, 800)
# The panel's "Shut Down" in its power-key dialog (top left).
SHUT_DOWN_BUTTON = (108, 193)


# -- pure (host-tested in test_vm_tests.py) ------------------------------------


def boot_verdict(serial):
    """What the boot test saw on the serial console: (secure_boot, login)."""
    return bool(SECURE_BOOT_LINE.search(serial)), bool(
        LOGIN_LINE.search(serial)
    )


def kernel_verdict(serial):
    """The kernel's (major, minor) from its banner, and whether it is new
    enough for AEMU's GPU memory: ((7, 3), True); (None, False) unseen."""
    match = KERNEL_LINE.search(serial)
    if not match:
        return None, False
    version = (int(match.group(1)), int(match.group(2)))
    return version, version >= MIN_KERNEL


def qemu_boot_test_command(image, vars_copy, qmp=None, disk=None, forwards=()):
    """QEMU with Debian's Secure Boot OVMF (Microsoft keys enrolled, Secure Boot
    on), as run in the container; the image is never written (snapshot).

    With `qmp` (a socket path), the session test's machine: enough memory and
    CPUs for the nested emulator, a virtio GPU for X, a tablet, and QMP for
    screenshots, keys, the pointer and the network cable. With `disk` (a qcow2 overlay over the
    image), the machine boots and writes that instead. `forwards` are
    (container port, machine port) pairs on the machine's user network.
    """
    session = qmp is not None
    command = [
        "qemu-system-x86_64",
        "-machine",
        "q35,smm=on,accel=kvm",
        "-cpu",
        "host",
        "-m",
        "7168" if session else "2048",
        "-smp",
        "4" if session else "2",
        "-global",
        "driver=cfi.pflash01,property=secure,value=on",
        "-drive",
        "if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd",
        "-drive",
        f"if=pflash,format=raw,unit=1,file={vars_copy}",
        "-drive",
        f"if=virtio,format=qcow2,file={disk}"
        if disk
        else f"if=virtio,format=raw,snapshot=on,file={image}",
        "-display",
        "none",
        "-serial",
        "stdio",
        "-no-reboot",
    ]
    if session:
        command += [
            "-vga",
            "none",
            "-device",
            "virtio-vga",
            "-device",
            "qemu-xhci",
            "-device",
            "usb-tablet",
            # A sound card for the host's PipeWire (B6), heard by nobody.
            "-audiodev",
            "none,id=snd0",
            "-device",
            "intel-hda",
            "-device",
            "hda-duplex,audiodev=snd0",
            "-qmp",
            f"unix:{qmp},server,nowait",
        ]
    if session or forwards:
        # A cable the test can unplug: QMP `set_link n0 off` (B5).
        netdev = "user,id=n0" + "".join(
            f",hostfwd=tcp::{outer}-:{inner}" for outer, inner in forwards
        )
        command += ["-netdev", netdev, "-device", "virtio-net-pci,netdev=n0"]
    return command


def ppm_header(ppm):
    """(width, height, offset of the pixels) of a binary PPM (P6, 8 bits), as
    QEMU's screendump writes it."""
    fields = []
    pos = 0
    while len(fields) < 4:
        while ppm[pos : pos + 1].isspace():
            pos += 1
        if ppm[pos : pos + 1] == b"#":
            pos = ppm.index(b"\n", pos) + 1
            continue
        end = pos
        while not ppm[end : end + 1].isspace():
            end += 1
        fields.append(ppm[pos:end])
        pos = end
    if fields[0] != b"P6" or fields[3] != b"255":
        raise ValueError("not an 8-bit binary PPM")
    return int(fields[1]), int(fields[2]), pos + 1


def ppm_pixel(ppm, x, y):
    """The (r, g, b) at (x, y) of a binary PPM."""
    width, _, data = ppm_header(ppm)
    offset = data + (y * width + x) * 3
    return tuple(ppm[offset : offset + 3])


def fills_screen(ppm):
    """Whether the guest's picture reaches every corner of the screen: X's
    root window (no window manager) is black where AEMU's window is not."""
    width, height, _ = ppm_header(ppm)
    corners = [
        (2, 2),
        (width - 3, 2),
        (2, height - 3),
        (width - 3, height - 3),
    ]
    return all(ppm_pixel(ppm, x, y) != (0, 0, 0) for x, y in corners)


def session_overlay_command(image, overlay):
    """qemu-img making the session test's disk: the image under a larger
    overlay, so the image itself is never written."""
    return [
        "qemu-img",
        "create",
        "-q",
        "-f",
        "qcow2",
        "-b",
        image,
        "-F",
        "raw",
        overlay,
        SESSION_DISK_SIZE,
    ]


def is_desktop(ppm):
    """Whether the screen shows the desktop's wallpaper: the greeter's screens
    are grey, the wallpaper is not (sampled away from panel and dock)."""
    width, height, _ = ppm_header(ppm)
    points = [
        (width // 10, height // 2),
        (width // 2, height * 3 // 8),
        (width * 7 // 8, height * 5 // 8),
    ]
    colourful = 0
    for x, y in points:
        pixel = ppm_pixel(ppm, x, y)
        if max(pixel) - min(pixel) > 40:
            colourful += 1
    return colourful >= 2


QCODES = {
    " ": "spc",
    "-": "minus",
    ".": "dot",
    "\n": "ret",
    "\t": "tab",
    "\x1b": "esc",
}


def key_presses(text):
    """QMP `send-key` qcode chords typing `text` on a US keyboard."""
    presses = []
    for ch in text:
        if ch.isupper():
            presses.append(["shift", ch.lower()])
        else:
            presses.append([QCODES.get(ch, ch)])
    return presses


def pointer_path(target, screen):
    """Absolute host positions that put the guest's pointer at `target`.

    AEMU holds the mouse capture: it re-centres the host pointer after each
    move and sends the guest the offset from the centre, 1:1. So: offsets to
    the corner until the guest's pointer is clamped there, then the centre
    plus the target.
    """
    width, height = screen
    centre = (width // 2, height // 2)
    return [(0, 0), centre] * 3 + [
        (centre[0] + target[0], centre[1] + target[1])
    ]


def ssh_command(port, user, key, remote):
    """ssh to the session test's forwarded port on the workstation's
    loopback; the machine's host keys are new each time, so not recorded."""
    return [
        "ssh",
        "-i",
        key,
        "-p",
        str(port),
        "-o",
        "StrictHostKeyChecking=no",
        "-o",
        "UserKnownHostsFile=/dev/null",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "LogLevel=ERROR",
        f"{user}@127.0.0.1",
        remote,
    ]


def menu_verdict(serial, distributable):
    """Whether the boot menu was shown, with Developer mode exactly when the
    image is not distributable."""
    shown = bool(MENU_LINE.search(serial))
    developer = bool(DEVELOPER_ENTRY_LINE.search(serial))
    return shown and developer != distributable


def session_verdict(serial):
    """What the session test saw: (launcher started, power key forwarded)."""
    return bool(LAUNCHER_LINE.search(serial)), bool(
        POWER_KEY_LINE.search(serial)
    )


SSH_SKIPPED_LINE = re.compile(
    r"ssh\.service - .* skipped, unmet condition check "
    r"ConditionKernelCommandLine=camellia\.mode=developer"
)
SSH_LISTENING_LINE = re.compile(
    r"Listening on ssh\.socket|sshd\[\d+\]: Server listening"
)


def no_ssh_outside_developer(serial):
    """Whether a boot outside Developer mode skipped sshd and opened no port."""
    return bool(
        SSH_SKIPPED_LINE.search(serial)
    ) and not SSH_LISTENING_LINE.search(serial)


# B6's policy on the Debian side, read over Developer mode's ssh.
POLICY_PROBE = (
    "wpctl get-volume @DEFAULT_AUDIO_SINK@; "
    "wpctl inspect @DEFAULT_AUDIO_SINK@ | grep -w node.name; "
    'pw-dump | grep -c \'"application.process.binary": "qemu\' ; '
    "upower -d | grep critical-action"
)
# B7: every key of a chord reaches the guest (AEMU's window passed only keys
# that type text: no Ctrl, Alt or Super). The WM counts the keys it is given.
KEYS_SELECTOR = (
    "core/session-manager/session\\:session/camellia_wm:"
    "root/input:keys_processed_total"
)
KEYS_LINE = re.compile(r"keys_processed_total = (\d+)")
# Down and up for each key of these chords.
CHORDS = (["ctrl", "s"], ["alt", "a"], ["meta_l", "l"], ["ctrl"])
CHORD_EVENTS = sum(2 * len(chord) for chord in CHORDS)
QUIT_LINE = re.compile(r"camellia-launch: emulator quit")
STOPPED_LINE = re.compile(r"camellia-launch: stopped with the host")
RESTART_LINE = re.compile(r"camellia-launch: restarting the emulator")


def policy_verdict(probe):
    """(check, ok) pairs from POLICY_PROBE's output."""
    lines = probe.splitlines()
    volume = next((l for l in lines if l.startswith("Volume:")), "")
    counts = [l.strip() for l in lines if l.strip().isdigit()]
    return [
        (
            # On the sound card: PipeWire's dummy output is at 100% anyway.
            "host volume at 100% on the sound card",
            volume.split()[1:2] == ["1.00"]
            and "MUTED" not in volume
            and any("node.name" in l and "alsa_output" in l for l in lines),
        ),
        (
            "the emulator's audio reaches PipeWire",
            bool(counts) and int(counts[0]) > 0,
        ),
        (
            "a critical battery powers off",
            any("critical-action" in l and "PowerOff" in l for l in lines),
        ),
    ]


# -- side effects -------------------------------------------------------------


class OuterQmp:
    """QMP to the session test's QEMU, from the host (the socket is in a
    directory shared with the container)."""

    def __init__(self, path, timeout_s=60):
        deadline = time.monotonic() + timeout_s
        while True:
            try:
                self._sock = socket.socket(socket.AF_UNIX)
                self._sock.connect(path)
                break
            except OSError:
                self._sock.close()
                if time.monotonic() > deadline:
                    raise
                time.sleep(1)
        self._buf = ""
        self._read()
        self.command("qmp_capabilities")

    def _read(self):
        decoder = json.JSONDecoder()
        while True:
            buf = self._buf.lstrip()
            try:
                message, end = decoder.raw_decode(buf)
                self._buf = buf[end:]
                return message
            except ValueError:
                self._buf += self._sock.recv(65536).decode(errors="replace")

    def command(self, name, arguments=None):
        message = {"execute": name}
        if arguments:
            message["arguments"] = arguments
        self._sock.sendall((json.dumps(message) + "\n").encode())
        while True:
            reply = self._read()
            if "return" in reply or "error" in reply:
                return reply


class OuterBoot:
    """One boot of the image in the builder's QEMU, its serial console read
    by a thread, the container removed when it ends."""

    def __init__(
        self, builder, image, shared, name, overlay=False, forwards=()
    ):
        self.image = os.path.abspath(image)
        directory, base = os.path.split(self.image)
        self.shared = shared
        session = overlay
        qmp = "/shared/qmp.sock" if session else None
        disk = "/shared/disk.qcow2" if overlay else None
        script = "cp /usr/share/OVMF/OVMF_VARS_4M.ms.fd /tmp/vars.fd && "
        if overlay:
            script += (
                "{ [ -f /shared/disk.qcow2 ] || "
                + " ".join(
                    session_overlay_command(
                        f"/image/{base}", "/shared/disk.qcow2"
                    )
                )
                + "; } && "
            )
        script += "exec " + " ".join(
            qemu_boot_test_command(
                f"/image/{base}",
                "/tmp/vars.fd",
                qmp,
                disk,
                [(inner, inner) for _, inner in forwards],
            )
        )
        published = []
        for host_port, inner in forwards:
            published += ["-p", f"127.0.0.1:{host_port}:{inner}"]
        self.container = f"camellia-appliance-boot-{os.getpid()}"
        self.log = os.path.join(shared, f"serial-{name}.log")
        cmd = [
            "podman",
            "run",
            "--rm",
            "--name",
            self.container,
            "--device",
            "/dev/kvm",
            "-v",
            f"{directory}:/image:ro",
            "-v",
            f"{shared}:/shared",
            *published,
            builder,
            "sh",
            "-c",
            script,
        ]
        print("+ " + " ".join(cmd), flush=True)
        self.chunks = []
        self.proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
        )
        self._reader = threading.Thread(target=self._pump, daemon=True)
        self._reader.start()
        self._qmp = None

    def _pump(self):
        for line in self.proc.stdout:
            self.chunks.append(line)

    def serial(self):
        return "".join(self.chunks)

    def wait_for(self, pattern, timeout_s, poll_s=1.0):
        """Whether `pattern` appears on the serial console in time."""
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline and self.proc.poll() is None:
            if pattern.search(self.serial()):
                return True
            time.sleep(poll_s)
        return bool(pattern.search(self.serial()))

    def wait_exit(self, timeout_s):
        try:
            self.proc.wait(timeout=timeout_s)
            return True
        except subprocess.TimeoutExpired:
            return False

    def qmp(self):
        if self._qmp is None:
            self._qmp = OuterQmp(os.path.join(self.shared, "qmp.sock"))
        return self._qmp

    def screenshot(self, name):
        """A PPM screenshot (also kept as PNG for people); returns the PPM."""
        self.qmp().command(
            "screendump", {"filename": f"/shared/{name}.png", "format": "png"}
        )
        self.qmp().command("screendump", {"filename": "/shared/last.ppm"})
        with open(os.path.join(self.shared, "last.ppm"), "rb") as f:
            return f.read()

    def choose(self, entry):
        """Picks the boot menu's `entry` (0 is the default) while GRUB waits."""
        if not self.wait_for(MENU_LINE, BOOT_TEST_TIMEOUT_S, poll_s=0.1):
            return False
        for key in ["down"] * entry + ["ret"]:
            self.qmp().command(
                "send-key", {"keys": [{"type": "qcode", "data": key}]}
            )
            time.sleep(0.1)
        return True

    def cable(self, plugged):
        """Plugs or unplugs the machine's network cable."""
        self.qmp().command("set_link", {"name": "n0", "up": plugged})

    def press(self, chord):
        """One chord of QMP qcodes, e.g. ["ctrl", "s"]."""
        self.qmp().command(
            "send-key",
            {"keys": [{"type": "qcode", "data": k} for k in chord]},
        )

    def type(self, text):
        for chord in key_presses(text):
            self.qmp().command(
                "send-key",
                {"keys": [{"type": "qcode", "data": k} for k in chord]},
            )
            time.sleep(0.15)

    def click(self, target):
        width, height = TEST_SCREEN
        for x, y in pointer_path(target, TEST_SCREEN):
            self.qmp().command(
                "input-send-event",
                {
                    "events": [
                        {
                            "type": "abs",
                            "data": {"axis": "x", "value": x * 32767 // width},
                        },
                        {
                            "type": "abs",
                            "data": {"axis": "y", "value": y * 32767 // height},
                        },
                    ]
                },
            )
            time.sleep(0.4)
        # The nested guest draws slowly: let it see the pointer arrive.
        time.sleep(5)
        for down in (True, False):
            self.qmp().command(
                "input-send-event",
                {
                    "events": [
                        {
                            "type": "btn",
                            "data": {"down": down, "button": "left"},
                        }
                    ]
                },
            )
            time.sleep(0.15)

    def stop(self):
        # Killing podman's client leaves the container running: remove it.
        subprocess.run(
            ["podman", "rm", "-f", "-t", "0", self.container],
            check=False,
            capture_output=True,
        )
        self.proc.kill()
        self.proc.wait()
        self._reader.join(timeout=5)
        with open(self.log, "w", encoding="utf-8", errors="replace") as out:
            out.write(self.serial())


class Checks:
    """The session test's checks, printed as they are made."""

    def __init__(self):
        self.failed = []

    def __call__(self, name, ok):
        print(f"session test: {name}: {'ok' if ok else 'FAILED'}", flush=True)
        if not ok:
            self.failed.append(name)
        return ok


def boot_test(builder, image):
    """Boots `image` with Secure Boot enforced; True if it reached a login."""
    shared = os.path.abspath(image) + ".boot"
    shutil.rmtree(shared, ignore_errors=True)
    os.makedirs(shared)
    boot = OuterBoot(builder, image, shared, "boot")
    try:
        boot.wait_for(LOGIN_LINE, BOOT_TEST_TIMEOUT_S)
    finally:
        boot.stop()
    secure_boot, login = boot_verdict(boot.serial())
    distributable = is_distributable(image)
    menu = menu_verdict(boot.serial(), distributable)
    kernel, kernel_ok = kernel_verdict(boot.serial())
    kind = "distributable" if distributable else "developer"
    shown = ".".join(map(str, kernel)) if kernel else "NOT seen"
    print(
        f"boot test: Secure Boot {'enabled' if secure_boot else 'NOT seen'}, "
        f"login {'reached' if login else 'NOT reached'}, "
        f"{kind} menu {'as expected' if menu else 'WRONG'}, "
        f"kernel {shown}{'' if kernel_ok else ' (TOO OLD for AEMU GPU memory)'} "
        f"(serial log: {boot.log})"
    )
    return secure_boot and login and menu and kernel_ok


def keys_verdict(inspect_output):
    """The WM's key count from `ffx inspect show KEYS_SELECTOR`, or None."""
    match = KEYS_LINE.search(inspect_output)
    return int(match.group(1)) if match else None


def guest_keys(shared):
    """How many keys the guest's WM has been given, through ffx on the
    forwarded ssh port (an isolated ffx: no daemon of the user's)."""
    host_tools = os.path.join(FUCHSIA_DIR, "out", "default", "host-tools")
    result = subprocess.run(
        [
            os.path.join(host_tools, "ffx"),
            "--isolate-dir",
            os.path.join(shared, "ffx"),
            "-c",
            f"ffx.subtool-search-paths={host_tools}",
            "-t",
            f"127.0.0.1:{TEST_FUCHSIA_SSH_PORT}",
            "inspect",
            "show",
            KEYS_SELECTOR,
        ],
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    return keys_verdict(result.stdout)


def run_ssh(command):
    result = subprocess.run(
        command, capture_output=True, text=True, check=False, timeout=60
    )
    return result.stdout + result.stderr


def retry_ssh(command, expected, timeout_s):
    """Whether `command` prints `expected` before `timeout_s` runs out."""
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        result = subprocess.run(
            command, capture_output=True, text=True, check=False, timeout=60
        )
        if expected in result.stdout:
            return True
        time.sleep(10)
    print(f"  last ssh: {result.returncode} {result.stderr.strip()[:200]}")
    return False


def session_test(builder, image):
    """Four boots on a larger disk (this module's docstring); True if every
    check passed."""
    if is_distributable(image):
        print("session test: needs an operator image (Developer mode)")
        return False
    shared = os.path.abspath(image) + ".session"
    shutil.rmtree(shared, ignore_errors=True)
    os.makedirs(shared)
    check = Checks()

    boot = OuterBoot(builder, image, shared, "first", overlay=True)
    try:
        check(
            "Secure Boot and a login",
            boot.wait_for(LOGIN_LINE, BOOT_TEST_TIMEOUT_S)
            and all(boot_verdict(boot.serial())),
        )
        check(
            "first boot: camellia-data grown, the Fuchsia disk copied",
            boot.wait_for(DATA_COPIED_LINE, 60),
        )
        check(
            "launcher started on the live disk",
            boot.wait_for(LAUNCHER_LINE, SESSION_TIMEOUT_S)
            and bool(LIVE_BOOT_LINE.search(boot.serial())),
        )
        check(
            "online: no network prompt", bool(ONLINE_LINE.search(boot.serial()))
        )
        check(
            "window placed, focused, mouse captured",
            boot.wait_for(WINDOW_LINE, 180),
        )
        print(
            f"session test: giving the guest {SESSION_SETTLE_S} s", flush=True
        )
        time.sleep(SESSION_SETTLE_S)
        check(
            "Camellia fills the screen", fills_screen(boot.screenshot("setup"))
        )
        boot.type(f"{TEST_ACCOUNT}\t{TEST_PASSPHRASE}\t{TEST_PASSPHRASE}\n")
        time.sleep(60)
        boot.screenshot("recovery-key")
        boot.type("\n")  # "I have saved it"
        time.sleep(90)
        check(
            "account created, desktop shown",
            is_desktop(boot.screenshot("desktop")),
        )
        boot.qmp().command(
            "send-key", {"keys": [{"type": "qcode", "data": "power"}]}
        )
        check("power key forwarded", boot.wait_for(POWER_KEY_LINE, 30))
        time.sleep(30)
        boot.screenshot("power-dialog")
        boot.click(SHUT_DOWN_BUTTON)
        check(
            "Shut Down powers the guest off, then the host",
            boot.wait_for(GUEST_OFF_LINE, 120) and boot.wait_exit(120),
        )
        check("host powered off", bool(HOST_OFF_LINE.search(boot.serial())))
    finally:
        boot.stop()
    if check.failed:
        return False

    boot = OuterBoot(builder, image, shared, "second", overlay=True)
    try:
        check(
            "second boot: the live disk kept",
            boot.wait_for(DATA_KEPT_LINE, BOOT_TEST_TIMEOUT_S),
        )
        check(
            "launcher started on the live disk",
            boot.wait_for(LAUNCHER_LINE, SESSION_TIMEOUT_S)
            and bool(LIVE_BOOT_LINE.search(boot.serial())),
        )
        time.sleep(SESSION_SETTLE_S)
        boot.screenshot("login")
        boot.type(f"{TEST_PASSPHRASE}\n")
        time.sleep(90)
        check(
            "the account logs in after the reboot",
            is_desktop(boot.screenshot("desktop-again")),
        )
    finally:
        boot.stop()
    if check.failed:
        return False

    boot = OuterBoot(builder, image, shared, "try", overlay=True)
    try:
        # B5 on the way: started with the cable out, the console asks for a
        # network; the cable plugged in, its connection is found.
        menu = boot.wait_for(MENU_LINE, BOOT_TEST_TIMEOUT_S, poll_s=0.1)
        boot.cable(False)
        check("boot menu: Try Camellia chosen", menu and boot.choose(1))
        check(
            "offline: the console asks for a network",
            boot.wait_for(NETWORK_PROMPT_LINE, BOOT_TEST_TIMEOUT_S),
        )
        time.sleep(5)
        boot.screenshot("network-prompt")
        boot.cable(True)
        time.sleep(15)
        boot.type("\x1b")  # nmtui-connect: Esc quits
        check(
            "the cable plugged in, online after the prompt",
            boot.wait_for(ONLINE_AFTER_PROMPT_LINE, 60),
        )
        check(
            "Try Camellia boots the pristine disk",
            boot.wait_for(TRY_LINE, SESSION_TIMEOUT_S),
        )
        check(
            "no ssh outside Developer mode",
            no_ssh_outside_developer(boot.serial()),
        )
    finally:
        boot.stop()

    boot = OuterBoot(
        builder,
        image,
        shared,
        "developer",
        overlay=True,
        forwards=[(TEST_DEBIAN_SSH_PORT, 22), (TEST_FUCHSIA_SSH_PORT, 8022)],
    )
    try:
        check("boot menu: Developer mode chosen", boot.choose(2))
        check(
            "Developer mode forwards the guest's ssh",
            boot.wait_for(DEVELOPER_LINE, SESSION_TIMEOUT_S)
            and bool(LIVE_BOOT_LINE.search(boot.serial())),
        )
        check(
            "ssh to the Debian side",
            retry_ssh(
                ssh_command(
                    TEST_DEBIAN_SSH_PORT,
                    "camellia",
                    SSH_PRIVATE_KEY,
                    "journalctl -t camellia-launch -n 3 --no-pager",
                ),
                "camellia-launch",
                120,
            ),
        )
        check(
            "ssh to Fuchsia through AEMU (ffx's path)",
            retry_ssh(
                ssh_command(
                    TEST_FUCHSIA_SSH_PORT,
                    "fuchsia",
                    SSH_PRIVATE_KEY,
                    "echo camellia-guest-ok",
                ),
                "camellia-guest-ok",
                SESSION_TIMEOUT_S,
            ),
        )
        before = guest_keys(shared)
        for chord in CHORDS:
            boot.press(chord)
            time.sleep(1)
        time.sleep(5)
        after = guest_keys(shared)
        print(f"  guest keys: {before} -> {after}", flush=True)
        check(
            "Ctrl, Alt and Super chords reach Camellia",
            before is not None
            and after is not None
            and after - before == CHORD_EVENTS,
        )
        policy = run_ssh(
            ssh_command(
                TEST_DEBIAN_SSH_PORT, "camellia", SSH_PRIVATE_KEY, POLICY_PROBE
            )
        )
        print(policy, flush=True)
        for name, ok in policy_verdict(policy):
            check(name, ok)
        run_ssh(
            ssh_command(
                TEST_DEBIAN_SSH_PORT,
                "camellia",
                SSH_PRIVATE_KEY,
                # The bracket keeps pkill from matching its own shell.
                "pkill -TERM -f '[c]amellia_launch.py'",
            )
        )
        check(
            "the host stopping: the emulator quits, no restart",
            boot.wait_for(STOPPED_LINE, 60)
            and bool(QUIT_LINE.search(boot.serial()))
            and not RESTART_LINE.search(boot.serial()),
        )
    finally:
        boot.stop()
    print(
        f"session test: {'passed' if not check.failed else 'FAILED'} "
        f"(screenshots and serial logs: {shared})"
    )
    return not check.failed
