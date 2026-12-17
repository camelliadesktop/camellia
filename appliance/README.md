# The Camellia appliance image

> **A very early alpha, for trying Camellia, not the way forward.** The
> appliance runs Fuchsia inside an emulator (AEMU) on top of Debian, so
> Camellia gets the emulator's limits on top of the PC's. It exists so
> people can try Camellia on hardware they already have, today. The
> direction is Fuchsia running natively on real hardware (the Intel NUC
> first, README section 10), with no emulator in between; support for more
> hardware comes over time.

A raw disk image that boots a UEFI x86-64 machine, with Secure Boot on,
into Camellia: Debian underneath, a bare Xorg, and AEMU running the Fuchsia
disk on the host's GPU, without a Fuchsia checkout. Design:
[../documentation/h0d_appliance_live_image.md](../documentation/h0d_appliance_live_image.md)
section 7.

## Status

Run on one laptop, an ASUS Vivobook S (Intel Lunar Lake, Arc 140V), from a
USB 2 stick. Works: Secure Boot, the boot menu, Camellia fullscreen at the
panel's native resolution on the Intel GPU, Wi-Fi chosen at the network
prompt, sound through the laptop's speakers (Camellia Play and the
browser), every keyboard shortcut (Ctrl, Alt and Super), the touchpad,
restart, and Shut Down powering the machine off.

Known limits:
- **GPU-rendered apps are slow** with several open: the GPU browser's video
  plays a second or two and pauses and its sound stutters, and a new GPU
  window shows its border before its content. CPU-rendered apps do better.
  The cost is the emulator's GPU path; it is not being worked on here.
- **A slow stick is slow**: on a USB 2 stick the first boot's copy takes
  several minutes (its progress is on the screen) and apps start slowly.
- **Scrolling over the panel's audio applet changes the volume**, touchpad
  two-finger scrolls included.
- **A stick that fills up stops Camellia** (see Writing a stick for sizes):
  the console then says so and offers to power off.
- **If Camellia stops responding**, the keyboard cannot reach the machine
  underneath: the launcher takes every keyboard for the guest, so no key
  combination (Ctrl+Alt+F2, Ctrl+Alt+Backspace) switches away. Hold the
  power button for about five seconds to turn the machine off; accounts and
  files saved before then are kept.
- Not yet tried on hardware: suspend and resume, headphones, a system
  update, other machines (Intel first; AMD and Nvidia untested).

## Build

Needs podman and a current `fx build` (`workbench_eng.x64` with
`camellia_standalone`). From `$FUCHSIA_DIR`:

```
python3 src/camellia/appliance/build_appliance.py --boot-test
```

It writes `out/camellia_appliance/camellia-appliance-<commit>.img` (`-dirty`
when `src/camellia` has uncommitted changes), about 4.9 GB. A rebuild takes
under 10 minutes. `--boot-test` boots the result in QEMU with Debian's OVMF,
Microsoft's keys enrolled and Secure Boot enforced, and checks the serial
console for "Secure boot enabled", a login prompt and a kernel of at least
6.13. `--session-test` (about
45 minutes) boots it four times in that QEMU on a 16 GB disk (nested KVM,
SwiftShader): the first boot must grow `camellia-data`, copy the Fuchsia
disk, show Camellia filling the screen, create an account by typing, and
power the machine off through the power key and Camellia's "Shut Down"; the
second must log in to that account; the third chooses Try Camellia in the
boot menu with the network cable unplugged, which must ask for a network on
the console and, once the cable is back, boot the pristine disk with no ssh;
the fourth chooses
Developer mode and must answer ssh on the Debian side and, through AEMU, on
Fuchsia, show the host's audio at 100% with the emulator's stream in it and
UPower's critical action, pass Ctrl, Alt and Super chords to Camellia,
and, given SIGTERM, the launcher must stop the emulator cleanly. The QEMU
tests have no host GPU and a plain sound card, so the GPU path and laptop
sound cards are checked only on hardware. Screenshots and serial logs go to
`<image>.session/`. `--boot-test-only <image>` (with or without
`--session-test`) tests an existing image.

### An image to hand out

```
python3 src/camellia/appliance/build_appliance.py --distributable --boot-test
```

An image for anyone outside the operator's own machines (a download, a
stick given to a tester): `camellia-appliance-<commit>-dist.img`, with no
Developer mode. An operator's image puts the operator's public ssh key on
the Debian side, and its Developer mode, which anyone at the stick can
choose, opens Debian's sshd and Fuchsia's ssh to the local network; the
holder of the operator's private key then has a shell on Debian and root
in Camellia. A distributable image leaves out the menu entry, the key, and
`/usr/lib/camellia/developer-image`, without which the launcher and the
Developer mode units refuse `camellia.mode=developer` even when typed at
GRUB. The Fuchsia disk is still the eng build, but it is staged with an
empty `authorized_keys` instead of the builder's
`~/.ssh/fuchsia_authorized_keys`, so its ssh trusts no key (and nothing
forwards its port). The boot test checks the menu
matches the image; the session test needs an operator's image. A release
image (a user build, P0d) is still to come.

### Package versions: test every build

The image's Debian packages are not pinned: each build installs what Debian
trixie and trixie-backports carry that day (the kernel, Mesa, firmware and
everything else; only mkosi, in the builder container, is pinned). Two
builds of the same commit made weeks apart can differ, and a newer kernel or
Mesa can break the emulator on the GPU, which the QEMU tests cannot see
(they have no host GPU). So treat every new build as untested: run
`--boot-test` and `--session-test`, and boot it on real hardware (Wi-Fi,
sound, the GPU, the keyboard) before handing it to anyone. The packages in
an image are listed in its `/var/lib/dpkg/status`.

What it does:

1. Stages the UEFI Fuchsia disk with `ffx emu start --uefi --stage` in a
   private instance directory (OVMF, Gigaboot, `zircon_a`/`_b`).
2. Builds the builder container from `Containerfile` when that file has
   changed (mkosi, systemd-repart, QEMU, OVMF, gcc), converts the disk to
   qcow2, builds the host Vulkan layer (`tools/aemu_host_layer`) against the
   image's glibc, and runs mkosi with `mkosi/`.
3. Writes the boot menu onto the image's ESP.
4. Optionally tests the image (`vm_tests.py`).

## Layout

| Partition | Size | Contents |
|---|---|---|
| ESP (vfat) | 512 MB | Debian's signed shim (`EFI/BOOT/BOOTX64.EFI`), signed GRUB, the kernel and initrd, `SOURCES.md` |
| root (ext4) | about 4 GB | Debian trixie with Xorg, PipeWire and NetworkManager, and from trixie-backports the kernel (7.3: KVM before 6.13 cannot map AEMU's GPU memory), Mesa and the firmware (Intel, Realtek, MediaTek, Qualcomm, Broadcom Wi-Fi; SOF and Cirrus sound; Nvidia GSP); `/opt/camellia/aemu` (the AEMU prebuilt); `/opt/camellia/fuchsia` (`disk.qcow2`, OVMF code and variables, AEMU's `engine.json`, `VERSION`); `/opt/camellia/layer` (the host Vulkan layer) |
| `camellia-data` (ext4) | 256 MB in the image | grown to fill the stick at boot; the live Fuchsia disk (`/var/lib/camellia/fuchsia/disk.qcow2`), copied on the first boot |

## Boot menu

GRUB waits 3 s on three entries (two in a distributable image):

- **Camellia**: the live Fuchsia disk on `camellia-data`.
- **Try Camellia (Camellia saves nothing)**: the pristine disk, its writes
  in RAM; every boot starts at first setup, and accounts, apps and files go
  at power-off. Only Camellia saves nothing: the stick's Debian side keeps
  what it always keeps, among it a Wi-Fi network joined at the network
  prompt (with its password) and the system journal.
- **Developer mode**: as Camellia, plus the guest's ssh on port 8022 of the
  machine's address (`ffx target add <ip>:8022`, then `ffx log`, `inspect`
  and so on), and the Debian side's sshd (`ssh camellia@<ip>`, or
  `camellia.local`) with the build operator's
  `~/.ssh/fuchsia_authorized_keys`. The launcher logs the addresses. Only
  for a trusted network: the eng image trusts the operator's keys. Not in a
  distributable image (above).

## Network

The Debian side's NetworkManager joins a cable or a known Wi-Fi network by
itself, and Fuchsia reaches the network through it, behind the emulator's
NAT. When there is no connection after about 20 s at boot, the console shows
`nmtui-connect` to choose a Wi-Fi network (or plug a cable in), then
Camellia starts, online or not. Chosen networks are remembered until the
stick is written again.

## Writing a stick

The image is a whole disk, with its own partition table, so it goes over the
whole stick: `/dev/sdX`, never a partition such as `/dev/sdX1`. Written into
a partition, it nests inside the stick's old table; the firmware may still
start GRUB, which then stops at a `grub>` prompt with no menu. Find the stick
first (`usb` under TRAN, at the stick's size), since `dd` overwrites whatever
it is given, and unmount anything mounted from it:

```
lsblk -o NAME,SIZE,MODEL,TRAN,MOUNTPOINTS
sudo umount /dev/sdX?*
sudo dd if=camellia-appliance-<commit>.img of=/dev/sdX bs=4M conv=fsync status=progress
```

(Or Rufus or BalenaEtcher, which write the whole stick.)
Accounts and files live on the stick's `camellia-data`; writing the image
again erases them.

**Use a stick of 16 GB or more.** Camellia's disk on the stick starts at
about 0.8 GB and grows as it is used (accounts, files, installed apps,
system updates), up to 20 GB. What it can grow into is the stick less the
image's 5 GB: an 8 GB stick leaves about 3 GB, a 16 GB stick about 11 GB,
and a 32 GB stick all 20 GB. When the stick fills, Camellia stops (the
emulator pauses the guest rather than fail its writes, and the launcher
closes it), and the console explains and offers to power off; starting
again fills it again, so move to a larger stick. On a stick no larger than
the image there is no room for the live disk at all: every boot is as Try
Camellia. A USB 3 stick is much faster than a USB 2 one for the first
boot's copy and for starting apps.

## The session

tty1 logs the `camellia` user in (no password; the account is locked for
every other login), and its profile starts a bare Xorg (no window manager, no
host cursor) running `camellia-appliance-launch`
(`mkosi/mkosi.extra/usr/lib/camellia/camellia_launch.py`). The launcher:

- picks the Vulkan driver by the GPU's PCI vendor (Intel, then AMD, then
  Nvidia's NVK) and loads the layer, or falls back to SwiftShader;
- runs AEMU at the screen's native size, 1:1, and moves its window to the
  origin (its side toolbar then lies off the screen), focuses it and takes
  AEMU's mouse capture (closing its one-time dialog);
- takes each keyboard from X and sends its keys to the guest over QMP, so
  every key, Ctrl, Alt and Super chords included, reaches Camellia (AEMU's
  window passes only keys that type text); a keyboard plugged in after the
  start goes through AEMU's window, text only;
- boots the live Fuchsia disk on `camellia-data`, or, when there is none,
  the pristine one with its writes in RAM;
- gives the guest half the host's memory (2-8 GB) and all CPUs but one;
- sends the host's power key to the guest (logind ignores it), where Camellia
  asks to shut down; when the guest powers off it stops AEMU and powers the
  host off; it restarts AEMU after a crash, at most three times in two
  minutes, and then leaves a shell on tty1;
- when the host stops for another reason (a critical battery, an ssh
  `poweroff`), asks AEMU to quit, so the Fuchsia disk is closed cleanly, and
  does not restart it.

Power and audio: the lid and the suspend key suspend the machine, the
emulator with it (not on a dock); a critical battery (3%) powers it off;
idle does nothing on the host, as Camellia turns the screen off itself. The
host's audio outputs start at 100%, so Camellia's volume is the only level.

Its log: `journalctl -t camellia-launch` (also on the serial console, on a
machine that has one); the
guest's serial console: `~camellia/.local/state/camellia/guest-serial.log`.

## Files

- `build_appliance.py`: the one command; `test_build_appliance.py` tests its
  pure parts (run by `testing/run_all.py`'s host stage).
- `vm_tests.py`: its `--boot-test` and `--session-test` in QEMU;
  `test_vm_tests.py` tests their pure parts (verdicts, commands, input).
- `Containerfile`: the builder, with mkosi pinned (the boot menu is made
  from the `grub.cfg` it writes).
- `mkosi/mkosi.conf`: the distribution, packages and boot chain;
  `mkosi/mkosi.repart/`: the partitions; `mkosi/mkosi.sandbox/etc/apt/`:
  trixie-backports, pinned to the kernel, Mesa and the firmware;
  `mkosi/mkosi.postinst.chroot` makes the `camellia` user and masks what
  must not run.
- `mkosi/mkosi.extra/`, the session: the launcher
  (`usr/lib/camellia/camellia_launch.py`), the X session, tty1's autologin,
  logind's power key, the journal on the serial console;
  `test_camellia_launch.py` tests the launcher's pure parts.
- `camellia-data`: the repart definition that grows it, its mount, and
  `camellia-data.service` (`usr/lib/camellia/camellia_data.py`), which
  copies the Fuchsia disk on the first boot; `test_camellia_data.py` tests
  its plan.
- Developer mode: sshd's settings and its condition,
  `camellia-ssh-keys.service`, avahi's condition; the builder writes the
  boot menu onto the ESP after mkosi.
- The network prompt: `usr/lib/camellia/camellia_network.py`, run from
  tty1's login before X; `test_camellia_network.py` tests its plan.
- The power and audio policy: `etc/systemd/logind.conf.d/`,
  `etc/wireplumber/wireplumber.conf.d/`, `etc/UPower/UPower.conf`.
