# H0d — Appliance Live Image (Linux + KVM/gfxstream)

Status (2026-12-17): **done as a very early alpha.** Phase 1 runs Camellia
in AEMU on the workstation's GPU (§4-§6). Phase 2, the appliance image
(§7), builds in one command, passes its QEMU tests with Secure Boot, and
boots an Intel Lunar Lake laptop to a working Camellia with Wi-Fi, sound
and the full keyboard (§7.5). It is for trying Camellia on hardware people
already have, not the forward-looking design (§7.6). Using it:
[appliance/README.md](../appliance/README.md). Completed:
[ROADMAP.md](../ROADMAP.md), Epic H.

**Summary:** a raw disk image, written to a USB stick, that boots a UEFI
x86-64 machine with Secure Boot on. Debian drives the hardware (GPU, Wi-Fi,
audio, touchpad), and Fuchsia + Camellia run fullscreen in AEMU with
gfxstream Vulkan on the host GPU.

---

## 1. Hardware Strategy

Camellia's value is its shell and experience on Fuchsia, not a year of
clean-room GPU and display drivers for an ARM board.

| Option | 4K @ 60 Hz | Time to a usable desktop | Hardware |
| --- | --- | --- | --- |
| Raspberry Pi 4 | poor (VideoCore VI) | 7-11 months (display, `msd-v3d`, `v3dv` from scratch) | fixed |
| Raspberry Pi 5 | viable, lightweight | 8.5-13 months (RP1, HVS6, V3D 7.1) | fixed |
| Intel 10th-11th Gen (Tiger Lake) | excellent (Iris Xe) | weeks to 2-3 months (Fuchsia has `intel-display`, `msd-intel-gen`, `anv`, `iwlwifi`, `nvme`, `xhci`) | 1-2 reference models |
| Intel 12th Gen and later | excellent | 4-8+ months (GuC, display PHYs, SOF, Wi-Fi 6E/7, S0ix) | varied |
| Appliance image (H0d) | on the host GPU, through an emulator (§7.5) | done, alpha | x86-64 with a Mesa GPU |

Decision:
1. **The appliance image (H0d)**, a way to try Camellia now.
2. **Intel 11th Gen reference hardware (H0a / H0b / H0)**, Fuchsia native:
   the NUC 11 first, then one 11th Gen laptop. This is the direction.
3. Later Intel laptops.
4. Raspberry Pi 5, a deferred community port; Pi 4 is skipped.

---

## 2. Goals and Non-Goals

**Goals:**
1. Hardware-accelerated Camellia (`--gpu host`) on the workstation.
2. One image that boots mainstream x86-64 machines (Intel first) into
   Camellia fullscreen with GPU, Wi-Fi, touchpad and audio.
3. One known setup: Debian's kernel, Mesa and X server from fixed suites
   (trixie, trixie-backports) and fixed emulator flags. Package versions
   are not pinned (each build takes the suites' current ones), so every
   new build is tested before use (appliance/README.md, Package versions).
4. The machine's internal disk untouched.

**Non-goals:** replacing bare-metal bring-up (H0a/H0b/H0); performance
work on the emulated path (§7.6); non-KVM hosts; ARM64. Unlike
[H0b](h0b_live_usb.md), which boots Fuchsia on the bare metal with its own
drivers, H0d lets Linux drive the hardware.

---

## 3. Architecture

```
UEFI, Secure Boot (USB stick, raw GPT image)
  └─ shim -> GRUB -> Debian's signed kernel (trixie-backports)   (boot menu, §7.3)
       ├─ Mesa Vulkan drivers + the aemu_host layer (§4.4)
       ├─ PipeWire (audio), NetworkManager
       ├─ camellia-data partition: the live Fuchsia disk (§7.3)
       └─ tty1 autologin -> bare Xorg (no window manager) -> camellia-appliance-launch
            └─ AEMU (1:1 fullscreen, KVM + gfxstream Vulkan, QMP)
                 ├─ OVMF -> Gigaboot -> Fuchsia's full disk (A/B slots)
                 ├─ Intel HDA sound card (-> PipeWire, §6)
                 ├─ virtio-net (QEMU user NAT)
                 └─ virtio keyboard (fed over QMP, §7.3) and mouse
```

AEMU is the only hypervisor with a working Fuchsia GPU stack in F33. crosvm
+ gfxstream is not possible: `msd-virtio-gpu` implements only queries (no
connections, buffers or submission), gfxstream's Fuchsia guest transport is
a stub, and the default Rust `virtio-gpu-display` serves no
`fuchsia.gpu.virtio.Service` (build notes for later: §9.2).

---

## 4. Phase 1 — the host GPU on the workstation

Workstation: Intel Lunar Lake (Xe2, Arc 130V/140V), kernel driver `xe`,
Pop!_OS with Mesa 26 (ANV).

### 4.1 Launching FEMU on the host GPU

`tools/aemu_host_layer/run_femu_gpu_host.sh` does all of this, with the
§4.4 layer and §6's audio:

```bash
QT_QPA_PLATFORM=xcb \
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/intel_icd.json \
ffx emu start --device $FUCHSIA_DIR/local/camellia_emu_large.json --gpu host
```

- AEMU loads its own old Vulkan loader: it honours `VK_ICD_FILENAMES`,
  `VK_LAYER_PATH` and `VK_INSTANCE_LAYERS`, **not
  `VK_LOADER_DRIVERS_SELECT`**. Mesa's zink cannot start through it; AEMU's
  GL side uses the GPU's own Mesa driver.
- `QT_QPA_PLATFORM=xcb` avoids AEMU's swapchain failure on Wayland.
- `ffx emu start` passes its environment through to AEMU. AEMU's log,
  `$(ffx config get log.dir)/emulator-fuchsia-emulator.log`, names the GPU.
- In the guest, the `cpu+gpu` apps ([render/README.md](../render/README.md))
  choose wgpu when the device is not software Vulkan; their log says which.
- AEMU's window passes a key to the guest only by the text it types: Ctrl,
  Alt and Super chords and a modifier alone never arrive, whatever
  `forwardShortcutsToDevice` says (Ctrl+S saves AEMU's screenshot). The
  appliance works around it (§7.3); workstation FEMU does not.

### 4.2 The problem

Without the layer, AEMU 35.4.6 `--gpu host` on Lunar Lake fails twice:
- Mesa's ANV advertises `protectedMemory`, and FEMU's sysmem has no secure
  heap: Scenic crash-loops.
- Once booted: corrupted glyphs, icons and layout in wgpu apps, wallpaper
  showing through, a blank GPU browser page. The same guest stack is clean
  on SwiftShader.

### 4.3 Cause: memory caching on Lunar Lake

AEMU maps host Vulkan memory into the guest through a KVM memory slot
(`goldfish_address_space`). On Lunar Lake with `xe`, ANV's memory types 1
and 4 are `HOST_VISIBLE | HOST_COHERENT` without `HOST_CACHED`:
write-combined, read by the GPU without snooping the CPU caches. KVM maps
guest memory write-back (it ignores the guest's PAT), so the guest's writes
sit in the cache and the GPU reads stale bytes. A discrete GPU snoops over
PCIe, which is why Nvidia hosts are reported to work. Confirmed by §4.5.

### 4.4 The host layer

`VK_LAYER_CAMELLIA_aemu_host` (`tools/aemu_host_layer/aemu_host_layer.c`),
loaded into AEMU with `VK_LAYER_PATH=<dir>
VK_INSTANCE_LAYERS=VK_LAYER_CAMELLIA_aemu_host`:

- Memory properties: on every type that is `HOST_VISIBLE` without
  `HOST_CACHED`, clear `HOST_VISIBLE` and `HOST_COHERENT` (it stays
  `DEVICE_LOCAL`). Indices do not change, so nothing needs remapping;
  host-visible memory then comes only from the cached types. Only when a
  `HOST_VISIBLE | HOST_COHERENT | HOST_CACHED` type exists: Vulkan requires
  a host-visible coherent type, so a driver without a cached one is left
  as it is (logged). `test_aemu_host_layer.py` (host gcc) tests the rewrite.
- Features: clear `protectedMemory` and the `PROTECTED` memory type and
  queue bit, so the host's own Mesa boots Scenic unmodified.
- Logs the rewritten types once to stderr (AEMU's log).
- `CAMELLIA_LAYER_KEEP_WC=1` / `CAMELLIA_LAYER_KEEP_PROTECTED=1` turn each
  rewrite off for A/B runs; `CAMELLIA_LAYER_LOG_FORMATS=1` logs format
  queries (§9.3).

`run_femu_gpu_host.sh` builds it (`out/camellia_aemu_host_layer/`) and runs
FEMU with it (`--keep-wc`, `--keep-protected`, `--no-layer`, `--no-kvm`,
`--headless`, `--icd`, `--log-formats`, `--no-audio`, `--build-only`). The
appliance builds it in its builder container and always loads it.

Other hosts (E3, open): run with and without the layer on Nvidia, AMD and
a Tiger Lake (`i915`) host. Hosts whose GPU snoops all host-visible memory
should be clean either way. Support is claimed only where E3 has run.

### 4.5 Result

| | layer | `--keep-wc` (control) |
|---|---|---|
| Scenic | boots | boots |
| Files, Text Editor, Settings (wgpu on LNL) | clean | header icons garbled |
| Browser (GPU) page | drawn | blank |

The layer loads in each of AEMU's Vulkan instances, including the
`VulkanAllocateHostMemory` path AEMU turns on for Intel. The fault is host
memory caching, not gfxstream's translation. The opt-in GPU goldens
(`run_all.py --only gpu`) are made on SwiftShader and are not run against
this setup.

### 4.6 Where the real fix belongs

The defect is in gfxstream's host (AOSP `platform/hardware/google/gfxstream`;
in-tree `third_party/gfxstream/src/host/vulkan/VkDecoderGlobalState.cpp`,
`on_vkAllocateMemory`):

- gfxstream records each allocation's caching (`MAP_CACHE_WC`), and the
  virtio-gpu blob path can pass it on; AEMU's address-space path drops it.
- With `VulkanAllocateHostMemory`, gfxstream imports host pointers with the
  guest's `memoryTypeIndex` without checking
  `vkGetMemoryHostPointerPropertiesEXT` (VUID-VkMemoryAllocateInfo-memoryTypeIndex-01744).

Two upstreamable changes: when the transport cannot convey caching, report
only `HOST_CACHED` types as host-visible to the guest (the layer's rule,
guest-facing only); and intersect host-pointer imports with
`vkGetMemoryHostPointerPropertiesEXT`. Passing the caching through instead
(address-space device, a WC guest mapping, KVM honouring the guest's PAT)
is three projects. Fuchsia's AEMU prebuilt would need a roll either way;
until then the appliance ships the layer (H0u).

---

## 5. Frame timing on the host GPU

Method: sweep the pointer from the host (`wm-ctl`, about 100 moves a
second); the WM presents once per Scenic frame signal, so its rate follows
Scenic's. Measured from the WM's Inspect (`present_pipeline`) and a
`gfx,camellia` trace, with three apps tiled.

Unpatched, the host GPU runs a steady 30 fps at 1080p and 4K on a real
60 Hz vsync. The goldfish display driver
(`src/graphics/display/drivers/goldfish-display`) posts each frame to the
host on a tick and at once reports a vsync with the last frame whose fence
has signalled: the frame just posted is reported one vsync late, and
Scenic, with one frame in flight, composes every other vsync.

### 5.1 F1: the goldfish vsync fix

`third_party_patches/goldfish-display-vsync.patch`:
- A tick that posts a frame defers its vsync; the frame's sync event
  reports it with the tick's own timestamp, so vsyncs stay on the 60 Hz
  grid and nothing blocks. A late host is reported at the next tick: an
  honest 30 fps, never two vsyncs in a period.
- An unchanged configuration is not re-posted every tick.
- The decision is `VsyncSchedule` (`vsync-schedule.{h,cc}`), with six unit
  tests in `goldfish-unittests`.

| Host GPU + layer | Scenic composites/s | Vsync gap p95 |
|---|---|---|
| Unpatched, 1080p | 29.5 | 17.5 ms |
| `VsyncSchedule`, 1080p | 59.0 | 17.0 ms |
| `VsyncSchedule`, 4K (headless) | 61.6 | 17.0 ms |
| `VsyncSchedule`, a 60 fps video in Camellia Play | 60.0 | 16.9 ms |

No gaps over 50 ms in any run. A guest-side driver change, a candidate for
upstream (H0u).

---

## 6. Host audio

FEMU's device spec (`audio.model = "hda"`) gives the guest an Intel HDA
controller with QEMU's `hda-duplex` codec (F33 has no virtio-sound driver).

1. **Guest (F33 bug).** The QEMU codec driver's DML migration renamed its
   manifest to `meta/qemu.cm`, but the `intel_hda` assembly bundle and the
   thread-creation allowlist (`src/lib/driver_symbols/restricted_symbols.h`)
   still name `qemu-audio-codec.cm`, so the controller binds with no codec.
   `third_party_patches/intel-hda-qemu-codec.patch` gives the manifest its
   old name (`component_name`). `audio_core` then registers the card's
   output (default, plugged) and input. (`ffx audio list-devices` and
   `play` fail for their own reasons; tests use real apps.)
2. **Host.** `ffx` launches AEMU with `QEMU_AUDIO_DRV=none` unless it is
   set; `QEMU_AUDIO_DRV=pa` reaches PipeWire's PulseAudio server.
   `run_femu_gpu_host.sh` and the appliance's launcher set it, with
   `QEMU_PA_SAMPLES=1024`.

**Lip sync.** A test video flashes and beeps together once a second; a host
GStreamer pipeline captures a patch of the emulator window and a PipeWire
null sink, and pairs each flash with its beep (the method's own baseline on
a host player: -38 ms, +/-40 ms). In the GPU browser at 1080p:

| QEMU PulseAudio buffer (`QEMU_PA_SAMPLES`) | Audio after picture, 3 runs | Dropouts in beeps |
|---|---|---|
| default, 4096 (93 ms) | 88, 97, 109 ms | 10-17% |
| **1024** (used) | 19, 61, 63 ms | 0% |
| 512 | 47 ms | 59% |

With 1024, Camellia Play measures 67 ms with no dropouts, inside the
lip-sync tolerance (ITU-R BT.1359: noticeable from about 125 ms late). The
volume keys change the level the host receives.

**Microphone.** QEMU keeps a capture stream on the host's PipeWire, but a
1 kHz tone reaches `ffx audio record` about 25 dB down, choppy, and stalls
after 1.7 s of 60. Not usable; it waits for P7b's microphone grant.

---

## 7. Phase 2 — the appliance image

### 7.1 Shape

A raw GPT image, about 4.9 GB, built by `appliance/build_appliance.py` with
mkosi in a podman Debian trixie container from the current
`camellia_standalone` build and the AEMU prebuilt. The appliance needs no
`ffx`, product bundle or checkout: the launcher runs AEMU's `emulator`
directly on the staged UEFI Fuchsia disk. For the operator and a few
testers; a public release waits for P0d.

### 7.2 Decisions

1. **A raw GPT `.img`, not an ISO** (persistence needs a writable
   partition; `dd`, Rufus and Etcher write it), written to the whole stick.
   UEFI only. Partitions: ESP (512 MB); Debian root (ext4, with the
   pristine Fuchsia disk); `camellia-data` (ext4, grown to the stick on the
   first boot, the live Fuchsia disk).
2. **mkosi in a trixie container, one command**, the config in
   `src/camellia/appliance/`; the container pins mkosi, whose `grub.cfg` the
   boot menu is made from. live-build was rejected (ISO-centred).
3. **Debian trixie with the kernel, Mesa and firmware from
   trixie-backports** (`mkosi/mkosi.sandbox/etc/apt`: a source and a pin,
   read by mkosi's apt at build time only). AEMU maps the host GPU's memory
   into the guest (`GLDirectMem`), and KVM before Linux 6.13 refuses those
   pages ("kvm run failed Bad address" on the guest's first Vulkan client);
   trixie's kernel is 6.12. The backports kernel (7.3) is Debian's signed
   build. Backports kernels get security fixes later than trixie's;
   accepted for the alpha.
4. **Secure Boot on**, through Debian's signed chain: shim, signed GRUB
   (mkosi's `grub-signed`), the signed kernel. No unsigned modules, no
   proprietary drivers, no key enrolment.
5. **Every GPU Mesa drives, Intel first.** The launcher picks the Vulkan
   manifest by the GPU's PCI vendor (`intel_icd`, `radeon_icd`,
   `nouveau_icd`) and always loads the §4.4 layer; support is claimed only
   after E3. No Vulkan GPU: AEMU's SwiftShader (about 10 fps), with a
   notice.
6. **The launcher, `camellia-appliance-launch`**, runs `emulator`: size from
   `xrandr` (native pixels, 1:1 with `-no-hidpi-scaling -fixed-scale`;
   Camellia's `scale.factor` does HiDPI), the GPU's manifest and the layer,
   §6's audio, QEMU user networking (ports only in Developer mode), half
   the host's RAM (2-8 GB) and all cores but one. On an integrated GPU the
   guest's GPU memory is host memory outside `-m`, and the host needs page
   cache (and Try mode's writes).
7. **A bare Xorg, no window manager**: tty1 autologin of a locked `camellia`
   user starts X with only the launcher. The host blanks nothing; Camellia
   turns the screen off itself (F3).
8. **The Fuchsia disk lives on `camellia-data`**, copied from the root on
   the first boot.
9. **Updates are Camellia's own, in place**: apps from the Store; system
   updates by P0's A/B path (the guest boots UEFI from the full disk:
   OVMF, Gigaboot, `zircon_a`/`zircon_b`). Until P0c/P0d publish a release,
   from the operator's package server on the LAN, registered with the
   aliases `fuchsia.com` **and** `camelliadesktop.org` (without the
   second, `fail_fetch`). Reflashing is the recovery path and erases the
   accounts; the Debian side is updated by reflashing.
10. **Network:** the host's NetworkManager alone, Fuchsia behind QEMU's NAT;
    `nmtui-connect` on the console before X when offline. Camellia's Wi-Fi
    picker reaching it is later.
11. **Power:** x64 Fuchsia has had no ACPI power button driver since
    December 2023 (`dev-pwrbtn` deleted, `63c2b21a594`), so QMP's
    `system_powerdown` does nothing, on the NUC too. logind ignores the
    power key; the launcher sends it to the guest as the keyboard's power
    key, which Camellia handles (F3b). When the guest powers off, AEMU
    hangs in teardown, so the launcher watches QMP's `SHUTDOWN`, kills AEMU
    after 10 s and powers the host off. A restart reboots only the guest.
    Lid close suspends the host, VM included.
12. **Audio:** PipeWire in the `camellia` user's session, host volume at
    100% (Camellia owns the level), the sink following headphones.
13. **Boot menu**, from GRUB, a kernel argument the launcher reads:
    - *Camellia*: the live disk.
    - *Try Camellia (Camellia saves nothing)* (`camellia.mode=try`): the
      pristine disk with `snapshot=on`, its writes in a tmpfs; no live disk
      is made. The claim is Camellia's alone: the root partition is
      writable, so a Wi-Fi network joined at the prompt (with its password)
      and the journal stay on the stick.
    - *Developer mode* (`camellia.mode=developer`): as Camellia, plus the
      guest's ssh forwarded to port 8022 on the LAN (`ffx target add
      <ip>:8022`; the eng build trusts the operator's key) and Debian's
      `sshd` (key only, the `camellia` user) and mDNS. Off in the other
      entries: the eng image carries the operator's keys. Absent from a
      distributable image (`--distributable`), whose Fuchsia is also staged
      with an empty `authorized_keys`, so its ssh trusts no key.
14. **The Fuchsia build is `workbench_eng.x64` with `camellia_standalone`**
    until P0d makes a release build.
15. **Licences:** a `SOURCES.md` on the ESP names the AEMU and QEMU prebuilt
    versions and their sources, enough while the image goes to a few
    testers. Debian's packages carry their own.

### 7.3 How it works

- **Boot.** Debian's `shimx64.efi.signed` as `EFI/BOOT/BOOTX64.EFI`,
  `grubx64.efi.signed`, the signed kernel. The builder replaces mkosi's
  one-entry `grub.cfg` on the ESP (`mtools`) with the three entries of
  decision 13 and a 3 s timeout. The kernel's command line is `console=tty0
  audit=0`; the menu adds `console=ttyS0,115200` and
  `systemd.journald.forward_to_console=1` (journald's copy of the journal,
  to `TTYPath=/dev/ttyS0`, where the QEMU tests read the launcher) only when
  GRUB's `serial` finds a UART (a console on a missing serial port stalls
  every kernel message on a laptop). GPU, Wi-Fi, Bluetooth, sound, camera and accelerator drivers are
  left out of mkosi's kernel-modules initrd (`KernelModulesInitrdExclude`;
  with their firmware it does not fit the ESP) and load from the root.
- **Firmware and packages.** `non-free-firmware`: Intel Wi-Fi and
  Bluetooth, SOF sound, `wireless-regdb`, and the common Realtek,
  MediaTek, Qualcomm and Broadcom Wi-Fi, Cirrus amplifier and Nvidia GSP
  firmware; `xe` drives Lunar Lake's GPU. Only display, input, sound and
  network reach the guest: a webcam or Bluetooth device never reaches
  Camellia. The image installs no Recommends, so it names the ones it
  needs: `wpasupplicant` (NetworkManager's Wi-Fi), `alsa-ucm-conf` (PipeWire
  drives a SOF card, most recent laptops, only with ALSA's UCM profiles),
  `alsa-topology-conf`, `rtkit`.
- **Persistence.** `systemd-repart` grows `camellia-data`, the last
  partition, to the end of the stick (a no-op after the first boot).
  `camellia-data.service`, before tty1's autologin, grows the ext4 and on
  the first boot copies the pristine disk to `fuchsia/disk.qcow2` under a
  temporary name (an interrupted copy is redone), flushing every 64 MB and
  writing its progress and time left to `/dev/console` (journald copies
  the journal only to a serial port, and only where there is one). If the partition cannot hold the disk and 1 GB
  more, nothing is copied and the launcher boots the pristine disk. The
  live disk runs `cache=writeback`: accounts survive a power cut. Try mode
  keeps `unsafe`.
- **The session.** tty1's autologin of `camellia` runs `startx` with only
  `camellia-appliance-launch` (Python, `/usr/lib/camellia/`). The launcher
  moves AEMU's window to the origin with `xdotool` (its toolbar off
  screen), passes `-no-nested-warnings -no-metrics`, focuses the window,
  clicks once to capture the relative mouse and closes AEMU's one-time
  dialog. If AEMU exits on its own it is restarted, at most three times in
  two minutes; then tty1 is left at a shell with the log's name.
- **A full stick.** When the live qcow2 cannot grow, QEMU (`werror=enospc`)
  pauses the guest and sends `BLOCK_IO_ERROR` with `nospace`. The launcher
  then quits the emulator over QMP (so QEMU closes the qcow2 itself),
  leaves `$XDG_RUNTIME_DIR/camellia/disk-full`, and does not restart it;
  tty1's profile explains on the console (a larger stick, 16 GB or more)
  and offers to power off. The guest loses what it had in flight, as on a
  power cut.
- **The keyboard.** Because AEMU's window passes only text (§4.1), the
  launcher takes each keyboard itself (an input device with letters, space
  and Ctrl; `EVIOCGRAB`, so X and AEMU see no keys) and sends each press
  and release over QMP `input-send-event`. AEMU hands the guest's virtio
  keyboard a QKeyCode's position in QEMU 2.12's enum as the Linux key
  code, so the launcher sends the QKeyCode at the Linux code's position
  (`QKEYCODES`; the power key, Linux 116, goes as `help`, and so do the
  host's power buttons). Repeats are left to the guest. A key that meets
  an emulator that has just gone is dropped, and an unplugged keyboard is
  let go; the others carry on. The mouse stays on AEMU's window; a keyboard
  plugged in after the start goes through AEMU's window (text only).
  Because every keyboard is taken, no key reaches Debian: a hung guest is
  left by holding the power button.
- **Network.** NetworkManager brings up a cable or a known Wi-Fi;
  `systemd-networkd` is masked. `camellia-network-prompt` waits up to 20 s
  in tty1's login; offline with a network card it runs `nmtui-connect`,
  then waits 15 s more, and Camellia starts whatever the outcome.
  `camellia` is in `netdev`, so a joined network is saved on the root
  partition. Under QEMU's NAT the panel's `reachability` reports IPv4 only
  `Local` (its ping does not pass slirp) though HTTPS works.
- **Audio and power policy.** WirePlumber starts the host's outputs at 100%
  (`device.routes.default-sink-volume`); logind: the lid and the suspend key
  suspend the host but not on a dock, no hibernation, nothing on idle;
  UPower powers off at 3% battery. A host poweroff from outside Camellia
  stops the session; the launcher catches SIGTERM and asks QEMU to quit
  over QMP so it closes the Fuchsia disk. The guest gets no warning and is
  told no battery level (its power applet shows mains).
- **Developer mode.** `hostfwd=tcp::8022-:22`; `ssh.service`,
  `camellia-ssh-keys.service` (each stick's own host keys) and avahi
  (`camellia.local`) run only under
  `ConditionKernelCommandLine=camellia.mode=developer` and the marker
  `/usr/lib/camellia/developer-image`, which a distributable image lacks;
  `ssh.socket` is masked. The builder installs the operator's
  `~/.ssh/fuchsia_authorized_keys`. Gigaboot names the target
  `fuchsia-5254-...` from the MAC; `ffx` by address is unaffected.

### 7.4 Tests

All from `$FUCHSIA_DIR`; [appliance/README.md](../appliance/README.md) has
the commands. The unit tests (`appliance/test_*.py`) run in `run_all.py`'s
host stage.

- **`--boot-test`** boots the image in QEMU with Debian's OVMF, Microsoft's
  keys enrolled and Secure Boot enforced, and checks "Secure boot enabled",
  a login prompt, a kernel of at least 6.13, and that the boot menu matches
  the image kind.
- **`--session-test`** (about 45 minutes) boots it four times on a 16 GB
  disk (nested KVM, so AEMU on SwiftShader), driven over the outer QEMU's
  QMP:
  1. Grows `camellia-data`, copies the disk, logs "online", shows first
     setup filling the screen, creates an account by typing, then shuts
     down through the power key's "Shut down now?" and "Shut Down" (the
     machine powers off).
  2. Logs in to that account.
  3. Try Camellia with the cable unplugged: the network prompt, then the
     pristine disk with no ssh once the cable is back.
  4. Developer mode: ssh to Debian and through 8022 to Fuchsia; the host
     volume at 100% and AEMU's stream in PipeWire (the test machine has an
     HDA card); UPower's critical action; SIGTERM to the launcher quits the
     emulator cleanly; and Ctrl+S, Alt+A, Super+L and Ctrl alone reach the
     WM (14 keys in its Inspect, read with an isolated `ffx`).

The QEMU tests have no host GPU and a plain HDA sound card: the KVM GPU
mapping, SOF sound and the real panel are covered only by hardware runs.

### 7.5 Hardware status

Run on an ASUS Vivobook S (Lunar Lake, Arc 140V, Wi-Fi 7 BE201, 1920x1200,
16 GB) from an 8 GB SanDisk Cruzer Micro (USB 2, about 2.6 MB/s to write):

| | Result |
|---|---|
| Boot | Secure Boot on; the menu; every entry boots |
| First boot | progress on screen; the copy takes about 4.5 minutes on that stick |
| Display | Camellia fullscreen at the native 1920x1200, 1:1, on the Intel GPU |
| Wi-Fi | chosen at the prompt, Camellia online |
| Sound | Camellia Play and the browser through the laptop's speakers |
| Keyboard | Ctrl, Alt and Super shortcuts (Ctrl+S, Ctrl+A, Ctrl+C) |
| Touchpad | works; a two-finger scroll over the panel's audio applet changes the volume, as a wheel does |
| Power | restart from Camellia; Shut Down powers the laptop off |
| Speed | CPU-rendered apps fine; GPU-rendered apps slow with several open: the GPU browser's video plays a second or two and pauses, its sound stutters, a new GPU window shows its border before its content |

The host journal shows no GPU or sound error while GPU apps are slow (the
guest had 7.7 GB and 7 CPUs): the cost is the emulated GPU path (gfxstream
and goldfish, the browser's NV12 fallback, §9.3), and the stick's speed at
app start. Not pursued (§7.6).

Not yet checked on hardware: a real suspend and resume, headphones taking
over the output, a system update from the package server, a second Intel
machine, AMD and Nvidia.

### 7.6 What the appliance is, and is not

The appliance is a very early alpha, made so people can try Camellia on
hardware they already have: one stick, no Fuchsia checkout, Debian driving
the machine. It is not the forward-looking design. Camellia runs inside an
emulator there, and carries the emulator's costs on top of the PC's: every
GPU frame crosses gfxstream and goldfish, video falls back from NV12 in the
guest, and keys and the pointer pass through AEMU. Its hardware support is
whatever Debian drives, and it has run on one laptop. The direction is
Fuchsia running natively on real hardware, with Camellia drawing on the GPU
through Fuchsia's own drivers: the Intel NUC first (H0a, H0b; README
section 10), then more machines over time. Work on the appliance is limited
to keeping it booting and usable; performance work goes to the native path.

### 7.7 Known limits and later

Accepted for the alpha:
- Try mode's overlay in RAM is not capped (Try is light use).
- A host stopping from outside Camellia does not warn the guest.
- The guest's 2 GB minimum on a small machine.
- The qcow2 grows up to its 20 GB, and a smaller `camellia-data` can fill
  (an 8 GB stick leaves about 3 GB): Camellia then stops with a message
  (§7.3). 16 GB or more is recommended.
- Once the live disk exists, a newer image's Fuchsia disk is ignored: a
  system update or a reflash brings a new build.
- MokManager lands as `mmx64.efi.signed`, not the `mmx64.efi` shim looks
  for; nothing needs it while no key is enrolled by hand.

Later, if the appliance goes on:
- Install to the internal disk (or Fuchsia on the bare metal, H0a).
- The Debian side updated in place (systemd-sysupdate, A/B roots).
- AMD and Nvidia (NVK) after E3 on each.
- A public release: P0d's release build, P0c's hosting, a formal source
  offer, signed downloads.

---

## 8. Acceptance Criteria

- **Phase 1 (met):** Camellia boots with `--gpu host` on ANV, Scenic
  composites over gfxstream, `cpu+gpu` apps render with wgpu without
  corruption, at 60 fps.
- **Phase 2 (met as an alpha):** one image, built by one command from the
  current tree and written to a USB stick, boots an Intel laptop with
  Secure Boot on into Camellia fullscreen at the panel's native resolution
  on the GPU, with Wi-Fi (through `nmtui`), touchpad, keyboard and audio;
  accounts survive a reboot; Try Camellia saves nothing of Camellia;
  Developer mode answers `ffx target add`; the power key and Shut Down
  power off cleanly; the internal disk is untouched. Not met: a second
  Intel machine and a system update on hardware (§7.5).

---

## 9. Appendix

### 9.1 AEMU launched directly (Fxfs boot)

FEMU's ordinary boot, without `ffx` (the appliance boots UEFI instead; its
launcher, `camellia_launch.py`, is the reference for that):

```bash
IMG="$HOME/.local/share/Fuchsia/ffx/emu/instances/fuchsia-emulator"
QT_QPA_PLATFORM=xcb \
VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/intel_icd.json \
VK_LAYER_PATH=$FUCHSIA_DIR/out/camellia_aemu_host_layer \
VK_INSTANCE_LAYERS=VK_LAYER_CAMELLIA_aemu_host \
QEMU_AUDIO_DRV=pa QEMU_PA_SAMPLES=1024 \
$FUCHSIA_DIR/prebuilt/third_party/android/aemu/release/linux-x64/emulator \
  -gpu host -window-size 1920x1080 -no-location-ui -verbose \
  -feature KVM,VirtioMouse,VirtioInput,GLDirectMem,HostComposition,Vulkan,RefCountPipe \
  -fuchsia -kernel $IMG/linux-x86-boot-shim.bin -initrd $IMG/fuchsia.zbi \
  -m 4096M -smp 4,threads=2 \
  -drive file=$IMG/fxfs.sparse.blk,format=raw,if=none,id=vdisk,cache=unsafe \
  -object iothread,id=iothread0 -device virtio-blk-pci,drive=vdisk,iothread=iothread0 \
  -machine q35 -cpu host,migratable=no,+invtsc -enable-kvm \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -device virtio-mouse-pci -soundhw hda \
  -netdev user,id=net0,restrict=off \
  -device virtio-net-pci,vectors=8,netdev=net0,mac=52:54:47:5e:82:ef,addr=0x4 \
  -device virtio-keyboard-pci \
  -serial stdio -parallel none -vga none \
  -append "TERM=dumb kernel.halt-on-panic=true kernel.serial=legacy zircon.nodename=fuchsia-aemu-host"
```

- `-fuchsia` takes no `-qemu` separator.
- **The keyboard comes after the network card**, as in ffx's order: before
  it, it takes PCI slot 4, `addr=0x4` fails, QEMU exits and AEMU hangs with
  no window.
- `ffx emu start --uefi` silently picks the plain QEMU engine (no
  gfxstream); the UEFI launch on AEMU is OVMF's code and variables as two
  `pflash` drives (`prebuilt/third_party/edk2/qemu-x64/`) and the staged
  `gpt_disk.img` in place of the boot shim, zbi and Fxfs disk.
- In a `debian:trixie-slim` container (`podman run --rm -it --security-opt
  label=disable --ipc=host --device /dev/kvm --device /dev/dri --group-add
  keep-groups -e DISPLAY -v /tmp/.X11-unix:/tmp/.X11-unix`; `--ipc=host` for
  MIT-SHM), AEMU's Qt `xcb` plugin needs: `libdbus-1-3`, `libdrm2`,
  `libegl1`, `libfontconfig1`, `libgl1`, `libice6`, `libnss3`,
  `libpng16-16t64`, `libpulse0`, `libsm6`, `libvulkan1`, `libx11-6`,
  `libx11-xcb1`,
  `libxcb-{cursor0,icccm4,image0,keysyms1,randr0,render-util0,shape0,xfixes0,xinerama0,xkb1}`,
  `libxcomposite1`, `libxdamage1`, `libxext6`, `libxfixes3`, `libxi6`,
  `libxkbcommon0`, `libxkbcommon-x11-0`, `libxrender1`, `libxtst6`,
  `mesa-vulkan-drivers`.

### 9.2 crosvm + gfxstream build notes (for when Fuchsia's virtio-gpu is finished)

Built in `debian:trixie-slim` from upstream sources:
- **aemu** (`platform/hardware/google/aemu`): `-DAEMU_COMMON_GEN_PKGCONFIG=ON
  -DAEMU_COMMON_BUILD_CONFIG=gfxstream`.
- **gfxstream** `HEAD`: delete `-DGFXSTREAM_MESON_BUILD=1` from
  `host/meson.build` (it skips `injectGraphicsAgents()` and aborts);
  configure with `-Dgfxstream-build=host`.
- **crosvm**: `cargo build --release --features "gfxstream,x"`; run with
  `--gpu "backend=gfxstream,context-types=gfxstream-vulkan,egl=true,glx=false,vulkan=true,wsi=vk,displays=[[mode=windowed[1920,1080]]]"`,
  the boot shim as kernel, `fuchsia.zbi` as initrd, and `kernel.serial=legacy`
  plus `earlycon` for the serial console.
- `backend=2d` boots to the desktop, but with R/B swapped, no clicks, and
  Scenic eventually aborting in lavapipe.

### 9.3 Video in the GPU browser: NV12 is refused in the guest

While a video plays in the GPU browser, the guest logs about 14 times a
second goldfish's `setBufferCollectionImageConstraintsImpl: none of the
specified formats is supported by device`, then sysmem's allocation
failure. The video plays: Chromium falls back and retries on the next
frame. AEMU's open files stay flat (about 350); the launcher raises its
limit anyway.

The layer's format log (`--log-formats`), YouTube on LNL: the host refuses
nothing after the browser starts; the one YUV query is NV12
(`VK_FORMAT_G8_B8R8_2PLANE_420_UNORM`, linear, transfer and sampled),
accepted. Goldfish's guest driver (`goldfish-opengl/system/vulkan_enc/ResourceTracker.cpp`,
`vkFormatTypeToSysmem`) maps only BGRA8, RGBA8, R8 and RG8 to sysmem, and
refuses anything else in the guest. So the refused format is very likely
NV12 (by elimination: the layer sees the host query, not goldfish's
decision). A fix would also need an NV12 host colour buffer from goldfish's
control device. Real hardware has no goldfish in the path, and the
appliance's GPU browser is slow with video (§7.5); not pursued.
