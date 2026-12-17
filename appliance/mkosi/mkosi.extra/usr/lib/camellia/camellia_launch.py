#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""camellia-appliance-launch: runs Camellia on the appliance (H0d B2).

Started by the `camellia` user's X session (`/usr/lib/camellia/xsession`) on a
bare Xorg with no window manager. It runs AEMU's `emulator` directly, with no
ffx (decision 6 of documentation/h0d_appliance_live_image.md section 7.2):

- the guest's resolution is the screen's, from xrandr (native pixels;
  Camellia's own scale handles HiDPI), and AEMU's window fills it 1:1: with no
  window manager AEMU places it at (100, 100), so the launcher moves it to the
  origin, which also pushes AEMU's side toolbar, placed to its right, off the
  screen. AEMU (the guest's mouse is relative) captures the pointer on the
  first click behind a one-time dialog: the launcher focuses the window,
  clicks once while the guest is still booting, closes the dialog and
  focuses the window again;
- the keyboards: AEMU's window passes a key only by the text it types, so
  the launcher takes each keyboard from X and sends its keys to the guest
  over QMP itself (Ctrl, Alt and Super chords included);
- the Vulkan driver is picked by the GPU's PCI vendor and the host layer is
  always loaded (decision 5); with no GPU Mesa drives, AEMU's SwiftShader;
- memory is half the host's (2-8 GB), CPUs all but one;
- the guest boots UEFI from the Fuchsia disk (decision 9): the live one on
  `camellia-data` when there is one, otherwise the pristine one on the
  root partition with every write kept in RAM, so Camellia saves nothing
  (the Debian side still keeps a Wi-Fi network joined, and its journal);
- the boot menu's entry (decision 13) comes as `camellia.mode=` on the
  kernel command line: `try` boots the pristine disk even when a live one
  exists; `developer` also forwards the guest's ssh port to the host's port
  8022 on the LAN, for `ffx target add <address>:8022`;
- power (decision 11): the host's power key goes to the guest as the
  keyboard's power key, which Camellia answers as its power button (F3b);
  when the guest powers off, the emulator is stopped after a grace period
  (AEMU hangs in its teardown) and the host powers off. A restart from
  Camellia reboots only the guest, inside the same emulator;
- a full stick: when the live disk cannot grow, QEMU pauses the guest; the
  launcher closes the emulator cleanly and leaves a message on the console
  (`DISK_FULL_MARKER`, read by the session's profile), with nothing more
  lost.

Logs go to the journal (`journalctl -t camellia-launch`); the guest's serial
console to ~/.local/state/camellia/guest-serial.log.
"""

import fcntl
import glob
import json
import os
import resource
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time

ROOT = "/opt/camellia"
AEMU = os.path.join(ROOT, "aemu", "emulator")
PRISTINE = os.path.join(ROOT, "fuchsia")
LAYER_DIR = os.path.join(ROOT, "layer")
LAYER_NAME = "VK_LAYER_CAMELLIA_aemu_host"
# The live Fuchsia disk, on camellia-data (camellia_data.py).
LIVE_DISK = "/var/lib/camellia/fuchsia/disk.qcow2"
ICD_DIR = "/usr/share/vulkan/icd.d"

# PCI vendor -> Mesa's Vulkan driver manifest, in order of preference: Intel
# is what E3 has checked; AMD (RADV) and Nvidia (NVK) are tried, not claimed.
GPU_VENDORS = (
    ("0x8086", "Intel", "intel_icd.json"),
    ("0x1002", "AMD", "radeon_icd.json"),
    ("0x10de", "Nvidia", "nouveau_icd.json"),
)

# Linux's KEY_POWER. It reaches the guest as every key does (key_commands).
LINUX_KEY_POWER = 116
# A, Z, space, left Ctrl: what makes an input device a keyboard.
KEYBOARD_KEYS = (30, 44, 57, 29)
EV_KEY = 1
INPUT_EVENT = struct.Struct("llHHi")

SHUTDOWN_GRACE_S = 10
QMP_CONNECT_TIMEOUT_S = 60
# The emulator is restarted after an unexpected exit, unless it exits this
# many times within RESTART_WINDOW_S.
RESTART_LIMIT = 3
RESTART_WINDOW_S = 120

# AEMU's main window title starts with this (its toolbar is "Emulator").
WINDOW_TITLE = "^Fuchsia Emulator"
WINDOW_TIMEOUT_S = 120
# How long the mouse capture's dialog is given to appear after the click.
DIALOG_WAIT_S = 10

# Left in the runtime directory when the stick is full; the session's profile
# (/etc/profile.d/camellia-session.sh) then explains on the console.
DISK_FULL_MARKER = "disk-full"

# Developer mode: the guest's ssh, on every host address.
DEVELOPER_SSH_PORT = 8022
# Present only in an image built for the operator (build_appliance.py without
# --distributable): without it `camellia.mode=developer`, typed at GRUB, is
# plain Camellia.
DEVELOPER_IMAGE = "/usr/lib/camellia/developer-image"

MAC = "52:54:47:5e:82:ef"
FEATURES = "KVM,VirtioMouse,VirtioInput,GLDirectMem,HostComposition,Vulkan,RefCountPipe"


# -- pure (host-tested in appliance/test_camellia_launch.py) -----------------


def pick_gpu(vendors, icds):
    """The GPU to render on: (name, manifest path) or None for SwiftShader.

    `vendors` are the PCI vendor ids of the DRM cards, `icds` the manifest
    file names present in ICD_DIR.
    """
    present = {v.strip().lower() for v in vendors}
    for vendor, name, icd in GPU_VENDORS:
        if vendor in present and icd in icds:
            return name, os.path.join(ICD_DIR, icd)
    return None


def screen_size(xrandr_output):
    """The screen's current size from `xrandr --current`: (width, height)."""
    for line in xrandr_output.splitlines():
        if line.startswith("Screen ") and " current " in line:
            current = line.split(" current ", 1)[1].split(",", 1)[0]
            width, height = (int(v) for v in current.split(" x "))
            return width, height
    raise ValueError("no current screen size in xrandr's output")


def guest_memory_mb(host_kb):
    """Half the host's memory, at least 2 GB and at most 8 GB."""
    return max(2048, min(8192, host_kb // 1024 // 2))


def guest_cpus(host_cpus):
    """All the host's CPUs but one."""
    return max(1, host_cpus - 1)


def has_key(capabilities_key, code):
    """Whether an input device's `capabilities/key` bitmap has `code`.

    The bitmap is space-separated hex words, most significant first, each
    the width of a long (64 bits here).
    """
    words = capabilities_key.split()
    index = code // 64
    if index >= len(words):
        return False
    try:
        word = int(words[len(words) - 1 - index], 16)
    except ValueError:
        return False
    return bool(word >> (code % 64) & 1)


def has_power_key(capabilities_key):
    """Whether an input device's `capabilities/key` bitmap has KEY_POWER."""
    return has_key(capabilities_key, LINUX_KEY_POWER)


def is_keyboard(capabilities_key):
    """Whether an input device is a typing keyboard (letters, space, Ctrl),
    not a power button, a lid or a mouse's extra buttons."""
    return all(has_key(capabilities_key, code) for code in KEYBOARD_KEYS)


# QEMU 2.12's QKeyCode enum (qapi/ui.json), in order. AEMU hands the guest's
# virtio keyboard a QKeyCode's position as the Linux key code (so the power
# key, Linux 116, is sent as `help`, position 116): Linux code L is sent as
# QKEYCODES[L]. Codes past the end do not reach the guest.
QKEYCODES = (
    "unmapped shift shift_r alt alt_r ctrl ctrl_r menu esc 1 2 3 4 5 6 7 8 9 "
    "0 minus equal backspace tab q w e r t y u i o p bracket_left "
    "bracket_right ret a s d f g h j k l semicolon apostrophe grave_accent "
    "backslash z x c v b n m comma dot slash asterisk spc caps_lock f1 f2 f3 "
    "f4 f5 f6 f7 f8 f9 f10 num_lock scroll_lock kp_divide kp_multiply "
    "kp_subtract kp_add kp_enter kp_decimal sysrq kp_0 kp_1 kp_2 kp_3 kp_4 "
    "kp_5 kp_6 kp_7 kp_8 kp_9 less f11 f12 print home pgup pgdn end left up "
    "down right insert delete stop again props undo front copy open paste "
    "find cut lf help meta_l meta_r compose pause ro hiragana henkan yen "
    "muhenkan katakanahiragana kp_comma kp_equals power sleep wake audionext "
    "audioprev audiostop audioplay audiomute volumeup volumedown mediaselect "
    "mail calculator computer ac_home ac_back ac_forward ac_refresh "
    "ac_bookmarks"
).split()


def key_commands(data):
    """QMP commands sending the guest each key press and release in `data`
    (evdev events), by Linux code. AEMU's window passes a key only by the
    text it types: Ctrl, Alt and Super chords, and modifiers alone, would
    never reach the guest, and AEMU would take some as its own shortcuts
    (Ctrl+S, its screenshot). Repeats are left to the guest."""
    commands = []
    for offset in range(0, len(data) - INPUT_EVENT.size + 1, INPUT_EVENT.size):
        _, _, kind, code, value = INPUT_EVENT.unpack_from(data, offset)
        if kind != EV_KEY or value not in (0, 1) or code >= len(QKEYCODES):
            continue
        commands.append(
            {
                "execute": "input-send-event",
                "arguments": {
                    "events": [
                        {
                            "type": "key",
                            "data": {
                                "down": value == 1,
                                "key": {
                                    "type": "qcode",
                                    "data": QKEYCODES[code],
                                },
                            },
                        }
                    ]
                },
            }
        )
    return commands


def power_key_commands(data):
    """key_commands for the power key alone: a power button device's other
    keys (a sleep button) are not the guest's."""
    return [
        command
        for command in key_commands(data)
        if command["arguments"]["events"][0]["data"]["key"]["data"]
        == QKEYCODES[LINUX_KEY_POWER]
    ]


def power_key_presses(data):
    """How many power key presses (not releases or repeats) `data` holds."""
    count = 0
    for offset in range(0, len(data) - INPUT_EVENT.size + 1, INPUT_EVENT.size):
        _, _, kind, code, value = INPUT_EVENT.unpack_from(data, offset)
        if kind == EV_KEY and code == LINUX_KEY_POWER and value == 1:
            count += 1
    return count


def emulator_env(base, gpu, layer_dir):
    """AEMU's environment for `gpu` (from pick_gpu)."""
    env = dict(base)
    env["QT_QPA_PLATFORM"] = "xcb"
    # Host audio through PipeWire's PulseAudio server, with H0d section 6's
    # buffer (about 25 ms behind the picture, no dropouts).
    env["QEMU_AUDIO_DRV"] = "pa"
    env.setdefault("QEMU_PA_SAMPLES", "1024")
    if gpu is not None:
        # AEMU's bundled loader ignores VK_LOADER_DRIVERS_SELECT.
        env["VK_ICD_FILENAMES"] = gpu[1]
        env["VK_LAYER_PATH"] = layer_dir
        env["VK_INSTANCE_LAYERS"] = LAYER_NAME
        # AEMU's GL side runs on the GPU's own Mesa driver (iris, radeonsi,
        # nouveau): Mesa's zink cannot make a Vulkan instance through
        # AEMU's bundled loader.
    return env


def boot_mode(cmdline, developer_image=True):
    """The boot menu's entry from the kernel command line: "camellia" (the
    default), "try" or "developer"; "developer" only in a developer image."""
    for arg in cmdline.split():
        key, _, value = arg.partition("=")
        if key == "camellia.mode" and value == "try":
            return value
        if key == "camellia.mode" and value == "developer" and developer_image:
            return value
    return "camellia"


def emulator_command(
    *,
    size,
    gpu,
    memory_mb,
    cpus,
    disk,
    persistent,
    ovmf_code,
    ovmf_vars,
    qmp_socket,
    serial_log,
    developer=False,
):
    """AEMU's command line: the UEFI boot from the full disk, at `size`."""
    width, height = size
    if persistent:
        # The guest's flushes reach the stick: accounts survive a power cut.
        disk_options = "format=qcow2,if=none,id=vdisk,cache=writeback"
    else:
        # Nothing is kept, so nothing needs flushing (ffx's choice).
        disk_options = "format=qcow2,if=none,id=vdisk,cache=unsafe,snapshot=on"
    return [
        AEMU,
        "-gpu",
        "host" if gpu is not None else "swiftshader_indirect",
        "-window-size",
        f"{width}x{height}",
        "-no-hidpi-scaling",
        # 1:1, never shrunk to leave room for the toolbar.
        "-fixed-scale",
        "-no-location-ui",
        "-no-nested-warnings",
        "-no-metrics",
        "-feature",
        FEATURES,
        "-fuchsia",
        "-drive",
        f"if=pflash,format=raw,readonly=on,file={ovmf_code}",
        "-drive",
        f"if=pflash,format=raw,snapshot=on,file={ovmf_vars}",
        "-m",
        f"{memory_mb}M",
        "-smp",
        str(cpus),
        "-drive",
        f"file={disk},{disk_options}",
        "-object",
        "iothread,id=iothread0",
        "-device",
        "virtio-blk-pci,drive=vdisk,iothread=iothread0",
        "-machine",
        "q35",
        "-cpu",
        "host,migratable=no,+invtsc",
        "-enable-kvm",
        "-device",
        "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-device",
        "virtio-mouse-pci",
        "-soundhw",
        "hda",
        "-netdev",
        "user,id=net0,restrict=off"
        + (f",hostfwd=tcp::{DEVELOPER_SSH_PORT}-:22" if developer else ""),
        # The keyboard after the network card: before it, it takes slot 4
        # and QEMU exits (H0d section 9.1).
        "-device",
        f"virtio-net-pci,vectors=8,netdev=net0,mac={MAC},addr=0x4",
        "-device",
        "virtio-keyboard-pci",
        "-qmp",
        f"unix:{qmp_socket},server,nowait",
        "-serial",
        f"file:{serial_log}",
        "-parallel",
        "none",
        "-vga",
        "none",
    ]


def window_move_command():
    """xdotool moving AEMU's main window to the screen's origin."""
    return [
        "xdotool",
        "search",
        "--sync",
        "--name",
        WINDOW_TITLE,
        "windowmove",
        "0",
        "0",
    ]


def new_windows(before, after):
    """The windows in `after` (xdotool's id lines) that `before` lacks."""
    old = set(before.split())
    return [w for w in after.split() if w not in old]


def should_restart(exits, now):
    """Whether to restart after an unexpected exit, given the exit times."""
    recent = [t for t in exits if now - t < RESTART_WINDOW_S]
    return len(recent) < RESTART_LIMIT


def disk_full(message):
    """Whether a QMP event says the guest's disk could not grow: QEMU's
    default (`werror=enospc`) then pauses the guest rather than fail its
    write."""
    data = message.get("data") or {}
    return message.get("event") == "BLOCK_IO_ERROR" and bool(
        data.get("nospace")
    )


def next_step(outcome, stopping, exits, now):
    """After the emulator ends: "poweroff" (the guest powered off: the host
    follows), "stop" (the host is stopping: never restart into it),
    "disk-full" (the stick is full: never restart into it), "restart", or
    "give-up". `outcome` is run_emulator's; `exits` includes this one."""
    if stopping or outcome == "stopped":
        return "stop"
    if outcome == "disk-full":
        return "disk-full"
    if outcome == "poweroff":
        return "poweroff"
    return "restart" if should_restart(exits, now) else "give-up"


# -- side effects ---------------------------------------------------------------


def log(message):
    print(f"camellia-launch: {message}", file=sys.stderr, flush=True)


def read(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read()
    except OSError:
        return ""


def drm_vendors():
    return [
        read(path)
        for path in glob.glob("/sys/class/drm/card[0-9]*/device/vendor")
    ]


def host_memory_kb():
    for line in read("/proc/meminfo").splitlines():
        if line.startswith("MemTotal:"):
            return int(line.split()[1])
    return 4 * 1024 * 1024


def keyboard_devices():
    return [
        os.path.join("/dev/input", os.path.basename(event))
        for event in sorted(glob.glob("/sys/class/input/event*"))
        if is_keyboard(read(os.path.join(event, "device/capabilities/key")))
    ]


def power_key_devices():
    """Power buttons; a keyboard's power key goes with its other keys."""
    devices = []
    for event in sorted(glob.glob("/sys/class/input/event*")):
        key = read(os.path.join(event, "device/capabilities/key"))
        if has_power_key(key) and not is_keyboard(key):
            devices.append(os.path.join("/dev/input", os.path.basename(event)))
    return devices


class Qmp:
    """The emulator's QMP socket: commands out, events to a callback."""

    def __init__(self, path, on_event):
        deadline = time.monotonic() + QMP_CONNECT_TIMEOUT_S
        while True:
            try:
                self._sock = socket.socket(socket.AF_UNIX)
                self._sock.connect(path)
                break
            except OSError:
                self._sock.close()
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.5)
        self._lock = threading.Lock()
        self._on_event = on_event
        self.send({"execute": "qmp_capabilities"})
        threading.Thread(target=self._pump, daemon=True).start()

    def send(self, command):
        with self._lock:
            self._sock.sendall((json.dumps(command) + "\n").encode())

    def _pump(self):
        decoder = json.JSONDecoder()
        buf = ""
        while True:
            try:
                data = self._sock.recv(65536)
            except OSError:
                return
            if not data:
                return
            buf += data.decode(errors="replace")
            while True:
                buf = buf.lstrip()
                try:
                    message, end = decoder.raw_decode(buf)
                except ValueError:
                    break
                buf = buf[end:]
                if "event" in message:
                    self._on_event(message)
                elif "error" in message:
                    log(f"QMP error: {message['error']}")


def send_commands(qmp, commands):
    """Sends `commands` to the emulator. False when it has gone (between a
    key and its send, an emulator that crashed or quit): those keys are
    dropped, and the caller carries on for the next emulator."""
    try:
        for command in commands:
            qmp.send(command)
        return True
    except OSError as e:
        log(f"QMP: send failed ({e}); dropped")
        return False


def open_devices(devices, grab, label):
    """Opens input `devices` (non-blocking), taking each from X and AEMU when
    `grab` (EVIOCGRAB; a grab ends when its descriptor closes)."""
    fds = []
    for device in devices:
        try:
            fd = os.open(device, os.O_RDONLY | os.O_NONBLOCK)
        except OSError as e:
            log(f"{label}: cannot open {device}: {e}")
            continue
        try:
            if grab:
                fcntl.ioctl(fd, EVIOCGRAB, 1)
        except OSError as e:
            log(f"{label}: cannot take {device}: {e}")
            os.close(fd)
            continue
        fds.append(fd)
        log(f"{label}: {device} to the guest")
    return fds


def pump_devices(fds, stop, on_data, label):
    """Calls `on_data` with each read from `fds` until `stop` is set or every
    device has gone. A device that goes (unplugged) is closed, and its grab
    with it; the others carry on."""
    while fds and not stop.is_set():
        ready, _, _ = select.select(fds, [], [], 1.0)
        for fd in ready:
            try:
                data = os.read(fd, INPUT_EVENT.size * 64)
            except BlockingIOError:
                continue
            except OSError as e:
                log(f"{label}: a device went away ({e})")
                fds.remove(fd)
                os.close(fd)
                continue
            on_data(data)


def forward_power_key(get_qmp, stop):
    """Sends the host's power buttons to the guest as the keyboard's power
    key (the key forward_keyboards sends for a keyboard's), until `stop` is
    set."""
    fds = open_devices(power_key_devices(), False, "power key")
    if not fds:
        log("power key: no device has one")
        return

    def on_data(data):
        commands = power_key_commands(data)
        if not commands:
            return
        qmp = get_qmp()
        if qmp is None:
            log("power key: no emulator to send it to")
            return
        if send_commands(qmp, commands) and power_key_presses(data):
            log("power key: sent to the guest")

    pump_devices(fds, stop, on_data, "power key")


# Linux's EVIOCGRAB: the reader alone gets the device's events.
EVIOCGRAB = 0x40044590


def forward_keyboards(get_qmp, stop):
    """Takes each keyboard from X (EVIOCGRAB) and sends its keys to the
    guest over QMP, until `stop` is set; the grab ends with the launcher. A
    keyboard plugged in later goes through AEMU's window."""
    fds = open_devices(keyboard_devices(), True, "keyboard")
    if not fds:
        log("keyboard: none taken; keys go through AEMU's window")
        return

    def on_data(data):
        commands = key_commands(data)
        if not commands:
            return
        qmp = get_qmp()
        if qmp is None:
            return
        if send_commands(qmp, commands) and power_key_presses(data):
            log("power key: sent to the guest")

    pump_devices(fds, stop, on_data, "keyboard")


def xdotool(*args):
    return subprocess.run(
        ["xdotool", *args],
        check=True,
        timeout=WINDOW_TIMEOUT_S,
        capture_output=True,
        text=True,
    ).stdout


def visible_windows():
    try:
        return xdotool("search", "--onlyvisible", "--class", "Emulator")
    except subprocess.CalledProcessError:
        return ""  # none yet


def prepare_window():
    """Places AEMU's window, gives it the keyboard and takes the mouse capture
    (its dialog closed), once the window is mapped."""
    try:
        subprocess.run(
            window_move_command(),
            check=True,
            timeout=WINDOW_TIMEOUT_S,
            capture_output=True,
        )
        window = xdotool("search", "--name", WINDOW_TITLE).split()[0]
        xdotool("windowfocus", window)
        before = visible_windows()
        width, height = screen_size(
            subprocess.run(
                ["xrandr", "--current"],
                check=True,
                capture_output=True,
                text=True,
            ).stdout
        )
        xdotool("mousemove", str(width // 2), str(height // 2), "click", "1")
        deadline = time.monotonic() + DIALOG_WAIT_S
        dialogs = []
        while not dialogs and time.monotonic() < deadline:
            time.sleep(0.5)
            dialogs = new_windows(before, visible_windows())
        for dialog in dialogs:
            xdotool("windowfocus", dialog)
            xdotool("key", "Return")
        time.sleep(1)
        xdotool("windowfocus", window)
        log(
            f"window placed at the origin and focused; mouse captured"
            f" ({len(dialogs)} dialog closed)"
        )
    except (OSError, subprocess.SubprocessError, IndexError, ValueError) as e:
        log(f"window not prepared: {e}")


def quit_emulator(proc, qmp):
    """QEMU quits by QMP, so it closes the disk itself: when the host is
    stopping (a poweroff from anywhere but Camellia: a critical battery,
    ssh), rather than dying with the X server; and when the stick is full."""
    if qmp is not None:
        try:
            qmp.send({"execute": "quit"})
        except OSError as e:
            log(f"QMP quit failed: {e}")
    try:
        proc.wait(timeout=SHUTDOWN_GRACE_S)
        log(f"emulator quit ({proc.returncode})")
    except subprocess.TimeoutExpired:
        log("emulator did not quit; killing it")
        proc.kill()
        proc.wait()


def run_emulator(command, env, qmp_socket, stopping):
    """Runs the emulator once: "poweroff" (the guest powered off),
    "stopped" (the host is stopping, `stopping` set), "disk-full" (the live
    disk could not grow and QEMU paused the guest) or "exited"."""
    try:
        os.unlink(qmp_socket)
    except FileNotFoundError:
        pass
    log("starting: " + " ".join(command))
    proc = subprocess.Popen(command, env=env)
    threading.Thread(target=prepare_window, daemon=True).start()
    shutdown = threading.Event()
    full = threading.Event()

    def on_event(message):
        name = message.get("event")
        if disk_full(message):
            if not full.is_set():
                log(
                    "the stick is full: the Fuchsia disk cannot grow, and "
                    "the guest is paused"
                )
            full.set()
        elif name == "SHUTDOWN":
            log(f"guest powered off: {message.get('data')}")
            shutdown.set()
        elif name in ("RESET", "POWERDOWN"):
            log(f"guest {name.lower()}")

    qmp = None
    try:
        qmp = Qmp(qmp_socket, on_event)
        log(f"emulator started (pid {proc.pid}), QMP connected")
    except OSError as e:
        log(f"QMP: no connection: {e}")
    run_emulator.qmp = qmp

    while proc.poll() is None and not shutdown.is_set():
        if stopping.is_set():
            log("the host is stopping: asking the emulator to quit")
            quit_emulator(proc, qmp)
            run_emulator.qmp = None
            return "stopped"
        if full.is_set():
            log("closing the emulator: Camellia cannot go on with a full stick")
            quit_emulator(proc, qmp)
            run_emulator.qmp = None
            return "disk-full"
        shutdown.wait(0.5)
    run_emulator.qmp = None
    if shutdown.is_set():
        try:
            proc.wait(timeout=SHUTDOWN_GRACE_S)
        except subprocess.TimeoutExpired:
            log(
                "emulator still running after the guest powered off; killing it"
            )
            proc.kill()
            proc.wait()
        return "poweroff"
    log(f"emulator exited with {proc.returncode}")
    return "exited"


run_emulator.qmp = None


def main():
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    # AEMU holds a file per GPU buffer and sync object; a soft limit of 1024
    # runs out under the GPU browser (H0d section 9.3).
    resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))

    size = screen_size(
        subprocess.run(
            ["xrandr", "--current"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    gpu = pick_gpu(drm_vendors(), set(os.listdir(ICD_DIR)))
    if gpu is None:
        log(
            "no Vulkan GPU found: rendering with SwiftShader (slow, about "
            "10 frames a second)"
        )
    else:
        log(f"GPU: {gpu[0]}, {gpu[1]}")

    cmdline = read("/proc/cmdline")
    developer_image = os.path.exists(DEVELOPER_IMAGE)
    mode = boot_mode(cmdline, developer_image)
    log(f"mode: {mode}")
    if not developer_image and "camellia.mode=developer" in cmdline.split():
        log("developer mode refused: this image is distributable")
    persistent = os.path.exists(LIVE_DISK) and mode != "try"
    disk = LIVE_DISK if persistent else os.path.join(PRISTINE, "disk.qcow2")
    if persistent:
        log(f"booting the live disk, {LIVE_DISK}")
    elif mode == "try":
        log("Try Camellia: booting the pristine disk, Camellia saves nothing")
    else:
        log(
            f"no {LIVE_DISK}: booting the pristine disk, Camellia saves "
            "nothing"
        )
    if mode == "developer":
        addresses = subprocess.run(
            ["hostname", "-I"], capture_output=True, text=True, check=False
        ).stdout.split()
        log(
            f"developer mode: the guest's ssh on port {DEVELOPER_SSH_PORT} of "
            f"{', '.join(addresses) or 'no address yet'} (and camellia.local)"
        )

    state = os.path.join(
        os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state")),
        "camellia",
    )
    os.makedirs(state, exist_ok=True)
    runtime = os.path.join(
        os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "camellia"
    )
    os.makedirs(runtime, exist_ok=True)
    qmp_socket = os.path.join(runtime, "qmp.sock")
    serial_log = os.path.join(state, "guest-serial.log")
    command = emulator_command(
        size=size,
        gpu=gpu,
        memory_mb=guest_memory_mb(host_memory_kb()),
        cpus=guest_cpus(os.cpu_count() or 2),
        disk=disk,
        persistent=persistent,
        ovmf_code=os.path.join(PRISTINE, "OVMF_CODE.fd"),
        ovmf_vars=os.path.join(PRISTINE, "OVMF_VARS.fd"),
        qmp_socket=qmp_socket,
        serial_log=serial_log,
        developer=mode == "developer",
    )
    env = emulator_env(os.environ, gpu, LAYER_DIR)
    marker = os.path.join(runtime, DISK_FULL_MARKER)
    try:
        os.unlink(marker)
    except FileNotFoundError:
        pass
    # QEMU puts the snapshot overlay in TMPDIR; /tmp is a tmpfs on trixie, so
    # nothing reaches the stick.
    env["TMPDIR"] = "/tmp"
    log(f"open files: {resource.getrlimit(resource.RLIMIT_NOFILE)[0]}")

    stopping = threading.Event()

    def on_term(signum, _frame):
        log(f"signal {signum}: the host is stopping")
        stopping.set()

    signal.signal(signal.SIGTERM, on_term)
    signal.signal(signal.SIGHUP, on_term)

    stop = threading.Event()
    for target in (forward_power_key, forward_keyboards):
        threading.Thread(
            target=target,
            args=(lambda: run_emulator.qmp, stop),
            daemon=True,
        ).start()

    exits = []
    while True:
        outcome = run_emulator(command, env, qmp_socket, stopping)
        if outcome == "exited":
            exits.append(time.monotonic())
        step = next_step(outcome, stopping.is_set(), exits, time.monotonic())
        if step == "restart":
            log("restarting the emulator")
            continue
        stop.set()
        if step == "poweroff":
            if os.environ.get("CAMELLIA_NO_POWEROFF"):
                return 0
            log("powering off the host")
            subprocess.run(["systemctl", "poweroff"], check=False)
            return 0
        if step == "stop":
            log("stopped with the host")
            return 0
        if step == "disk-full":
            # The session's profile reads it and explains on the console.
            with open(marker, "w", encoding="utf-8") as f:
                f.write(f"{disk}\n")
            return 0
        log(
            f"the emulator exited {RESTART_LIMIT} times in "
            f"{RESTART_WINDOW_S} s; giving up"
        )
        return 1


if __name__ == "__main__":
    if shutil.which(AEMU) is None and not os.path.exists(AEMU):
        sys.exit(f"camellia-launch: no emulator at {AEMU}")
    sys.exit(main())
