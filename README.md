<p align="center">
  <img src="camellia_wallpapers/masters/camellia-logo-color.svg" alt="Camellia" width="128" height="128">
</p>

# Camellia

> **Alpha software.** Camellia is under active development and is not
> ready for everyday use. It is provided as is, without warranty of any
> kind (see [LICENSE](LICENSE)); interfaces, storage formats and the setup
> steps below can change at any time, and a device's data may not survive an
> update. Development and testing happen on the **Fuchsia emulator (FEMU)**.
> The real-hardware instructions (the appliance image and the Intel NUC,
> section 10) are not yet fully tested.

Camellia is a desktop shell for [Fuchsia](https://fuchsia.dev): a
floating-first window manager and compositor, and a COSMIC-style desktop
around it, written in Rust.

It gives Fuchsia a complete single-display desktop: windows that float or tile,
with full chrome and animation; a panel with applets, a dock, a launcher and
notifications; Settings; encrypted per-user accounts with a login screen and
lock; a Files app, a system file chooser and a Text Editor; an app Store with
automatic updates and per-app permissions; a System Monitor; a curated font
collection; and a desktop that speaks the user's language. Apps are
[libcosmic](https://github.com/pop-os/libcosmic) applications, so COSMIC apps
port with little change (Files is cosmic-files, the Text Editor is
cosmic-edit).

Camellia builds **inside a Fuchsia source checkout**, at `//src/camellia`,
with Fuchsia's own tools (`fx`, `gn`, `ninja`). It is not a Cargo project.
It targets **Fuchsia F33** (`releases/f33`).

| Dark mode | Light mode |
|---|---|
| ![Camellia desktop in dark mode](documentation/screenshots/desktop-dark.jpg) | ![Camellia desktop in light mode](documentation/screenshots/desktop-light.jpg) |

---

## Contents

1. [Status](#1-status)
2. [Requirements](#2-requirements)
3. [Get Fuchsia F33](#3-get-fuchsia-f33)
4. [Add Camellia to the tree](#4-add-camellia-to-the-tree)
5. [Build](#5-build)
6. [Run it on the emulator](#6-run-it-on-the-emulator)
7. [Run the tests](#7-run-the-tests)
8. [Day-to-day development](#8-day-to-day-development)
9. [Updating apps and the system](#9-updating-apps-and-the-system)
10. [Real hardware](#10-real-hardware)
11. [How it fits together](#11-how-it-fits-together)
12. [Repository layout](#12-repository-layout)
13. [Troubleshooting](#13-troubleshooting)
14. [Further reading](#14-further-reading)
15. [Contributing and licence](#15-contributing-and-licence)

---

## 1. Status

Camellia runs as a complete desktop on the Fuchsia emulator (FEMU).

| Area | State |
|---|---|
| Window manager | Floating-first with opt-in tiling; maximize, snap, fullscreen and minimize; workspaces; popups and modal dialogs; drag-and-drop across apps; HiDPI scaling; keyboard layouts; restarted by a supervisor without losing apps |
| Shell | Panel with clock, display, volume, network, power, notifications, workspace and (optional) system monitor applets; dock; launcher; notifications; on-screen volume display; wallpapers |
| Accounts | Encrypted per-user Fxfs volumes, setup, login, lock and idle lock, restart and shut down |
| Apps | Files (cosmic-files), Text Editor (cosmic-edit), Calculator, system file chooser, Settings, Application Store, Camellia Play (local files & URLs), System Monitor (resources, apps with Quit and Force Quit, processes), Demo: Camellia Browser (Chromium's WebEngine; a demonstration, also built to draw pages on the GPU), About Camellia; copy and paste; file associations; Trash and Recents |
| App delivery | One signed package repository for the system and the apps; automatic app and system updates; per-app permissions with consent |
| Languages | Each account's languages, with the time zone and 24-hour clock, in Settings; dates, times and numbers in the first language's formats; Camellia's own text in English and ten more languages, other libcosmic apps in whatever they ship; fonts for all 85 languages and regional variants offered; right-to-left layout is a preview |
| Rendering | Apps draw on the CPU or, on a hardware GPU, through wgpu (Vulkan); the shell draws on the CPU; the browser's GPU build hands its pages to Vulkan. The emulator can run on an Intel host's GPU at 60 fps (section 6) |
| Tests | Unit tests, on-device end-to-end tests, screenshot goldens and scripted scenarios, in one command |
| Hardware | An appliance image runs Camellia on ordinary x86-64 PCs, Linux underneath and the emulator on the PC's GPU (section 10): a very early alpha, run on one Intel Lunar Lake laptop; native Fuchsia on the NUC is the direction |
| Not yet | Fuchsia itself on real hardware and 4K performance on the Intel NUC, Wi-Fi, multiple displays, typing Chinese, Japanese and Korean, a hosted release image; tabs, history and bookmarks in the browser. |

Open work is tracked in [ROADMAP_WM.md](ROADMAP_WM.md) and
[ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md); completed work, with a design
document per task, in [ROADMAP.md](ROADMAP.md).

---

## 2. Requirements

- **Linux x86-64** host. Plan for about **250 GB** of free disk for the
  Fuchsia checkout and one build, and **32 GB of RAM**. A full build and the
  emulator together can exhaust 32 GB, so stop the emulator before a large
  build.
- **KVM**, so the emulator is fast: install your distribution's `qemu-kvm`
  (or equivalent) and add yourself to the `kvm` group
  (`sudo usermod -a -G kvm $USER`, then log in again).
- **Optional: an Intel GPU with Mesa's Vulkan driver** (`libvulkan1` and
  `mesa-vulkan-drivers` on Debian/Ubuntu), and `gcc`, to run the emulator
  on your GPU (section 6). Without them the emulator renders in software
  (SwiftShader), which is what the tests use.
- `git`, `curl` and Python 3.

The steps below assume the checkout lives at `~/fuchsia`; any path works.
Section 3 sets `FUCHSIA_DIR` to it.

---

## 3. Get Fuchsia F33

Fuchsia is many git repositories plus prebuilt toolchains and binaries
(CIPD packages), all managed by **jiri**. The Fuchsia repository lists them,
and the companion **integration** repository pins each one to an exact
revision. Syncing to an integration commit therefore brings every repository,
every prebuilt and the toolchain to that release in one step.

**1. Bootstrap a checkout** (this downloads the current Fuchsia; step 3 moves
it to F33):

```bash
cd ~
curl -s "https://fuchsia.googlesource.com/fuchsia/+/HEAD/scripts/bootstrap?format=TEXT" \
  | base64 --decode > bootstrap.sh
bash bootstrap.sh            # creates ~/fuchsia; takes a while
```

**2. Put `fx` and `jiri` on your path** (add these to your shell's start-up
file):

```bash
export FUCHSIA_DIR=~/fuchsia
export PATH=$FUCHSIA_DIR/.jiri_root/bin:$PATH
source $FUCHSIA_DIR/scripts/fx-env.sh
```

**3. Sync to F33.** The `releases/f33` branch of `fuchsia.git` is commit
`08effcaa`, and integration commit `e469c5671bf5` pins exactly that. The
public integration repository has no `releases/f33` branch, so sync to the
commit:

```bash
cd $FUCHSIA_DIR
echo y | fx sync-to e469c5671bf5
```

`fx sync-to` checks out integration at that commit and runs
`jiri update -gc`: every jiri project (the git repositories, including the
ones `fuchsia.git` lists as submodules) goes to its pinned revision, and
every CIPD prebuilt is fetched. Expect it to take a long time on a fresh
checkout. It asks for confirmation, hence the `echo y`.

**4. Check it took:**

```bash
git -C $FUCHSIA_DIR log -1 --format='%h %s'    # 08effcaa9f7 [starnix][task] ...
cat $FUCHSIA_DIR/integration/MILESTONE         # 33
jiri status                                    # no project off its pin
```

`fx sync-to` refuses to run while the tree has local changes. Sync a fresh
checkout *before* section 4 adds Camellia's changes to it.

---

## 4. Add Camellia to the tree

Camellia lives at `$FUCHSIA_DIR/src/camellia`. It also changes a small,
recorded set of files elsewhere in the tree: Rust crate forks, build
configuration, and a handful of platform manifests. The blessed copies of
all of them live in this repository's
[`third_party_patches/`](third_party_patches/README.md). This section puts
them in place.

**1. Clone Camellia with its submodules.** The submodules are the pristine
upstream sources Camellia's forks are recorded against: libcosmic, winit,
softbuffer, cosmic-files, cosmic-edit and others.

```bash
cd $FUCHSIA_DIR
git clone --recurse-submodules https://github.com/camelliadesktop/camellia.git src/camellia
```

**2. Apply Camellia's patches to the Fuchsia tree.** These patches are
against F33 exactly and apply cleanly in this order:

```bash
cd $FUCHSIA_DIR
TP=src/camellia/third_party_patches
for p in cargo-toml cargo-config cargo-gnaw-cfg rust-crates-visibility \
         workbench mediaplayer session-manager-volumes \
         component-policy-package-cache component-policy-browser \
         chromium-web-engine-visibility pkg-cache-full-resolver \
         element-manager-dynamic-offers intel-display-nuc11 \
         assembly-setui-paths x64-board-no-fake-battery intel-hda-qemu-codec \
         goldfish-display-vsync bazel-visibility session-manager-monitor \
         component-policy-monitor notify-fuchsia-backend libc-efd-cloexec; do
  if patch -p1 -R --dry-run -s -f < $TP/$p.patch > /dev/null 2>&1; then
    echo "already applied: $p"; continue
  fi
  patch -p1 --forward < $TP/$p.patch || { echo "FAILED: $p"; break; }
done
mkdir -p local
cp $TP/local-BUILD.gn local/BUILD.gn
cp $TP/local-camellia_emu_large.json local/camellia_emu_large.json
```

What each patch does is listed in
[third_party_patches/README.md](third_party_patches/README.md). `//local`
holds Camellia's assembly override, which makes the device boot straight
into Camellia, and the emulator's 1920x1080 device spec.

**3. Configure a minimal build.** Vendoring the Rust crates needs a
configured build directory, and the full configuration needs the vendored
crates, so start with a configuration that does not include Camellia:

```bash
fx set workbench_eng.x64 --balanced --args=rust_cap_lints='"warn"' --cargo-toml-gen
```

**4. Deploy the forks and vendor the Rust crates:**

```bash
src/camellia/third_party_patches/sync-submodules.sh
```

The script verifies that each fork's patch still reproduces its blessed
copy. It then copies the forks into `third_party/rust_crates/forks/`,
restores the build-script stand-ins and the tested `Cargo.lock`, and runs
`fx update-rustc-third-party` to vendor every crate and regenerate the
build files. It ends with `=== Sync completed successfully ===`.

---

## 5. Build

**1. Configure the full build** (once; again only if you change it):

```bash
cd $FUCHSIA_DIR
fx set workbench_eng.x64 --balanced \
  --with //src/camellia --with //src/camellia:tests \
  --assembly-override=//local:camellia_standalone \
  --args=rust_cap_lints='"warn"' --cargo-toml-gen
```

- `workbench_eng.x64` is Fuchsia's workbench product for x86-64, the same
  for the emulator and the Intel NUC.
- `--with //src/camellia:tests` is needed for the tests. Test packages are
  test-only, and without it `fx test` silently finds nothing.
- `--assembly-override=//local:camellia_standalone` makes `camellia_session`
  the session the device boots, and puts the system in the image's base set
  and the applications in its cache set. The device therefore needs no
  package server.

**2. Build:**

```bash
fx build
```

A first build takes a few hours; later builds are incremental. Always build
with a bare `fx build`: it also assembles the system image, which is what
the emulator boots.

---

## 6. Run it on the emulator

**1. Start the emulator** on the image you just built:

```bash
ffx emu start --device $FUCHSIA_DIR/local/camellia_emu_large.json
```

Add `--headless` to run it without a window (the tests do). The device
spec gives the emulator a 1920x1080 landscape display, 4 CPUs, 8 GB of
memory, a sound card and a mouse. The emulator renders in software
(SwiftShader): everything works, but motion is visibly slower.

**On your GPU (Intel hosts).** For a smooth desktop, start the emulator
on the host's GPU with this script instead:

```bash
src/camellia/tools/aemu_host_layer/run_femu_gpu_host.sh
```

It builds a small Vulkan layer into `out/camellia_aemu_host_layer/` and
runs `ffx emu start --gpu host` with it loaded into the emulator, plus
the host's audio and HiDPI window scaling. The layer works around two
problems of Intel's Mesa driver under the emulator, which otherwise give
a crash-looping compositor or garbled apps. Camellia then runs at 60
frames a second, and the applications built for the GPU (Files, the Text
Editor, Settings, the Store) draw with it. It is tested on an Intel Lunar
Lake laptop with Mesa 26. `--headless`, `--device` and `-- <ffx
args>` work as above; `--icd <manifest>` picks another Vulkan driver
(other GPUs are untested); `--help` lists the rest. Details:
[documentation/h0d_appliance_live_image.md](documentation/h0d_appliance_live_image.md)
sections 4-6.

**2. Create the first account.** A fresh device boots into the setup
screen. Choose a name and a passphrase there; the recovery key is shown
once. You can also do it from the host:

```bash
M=core/session-manager/session:session/camellia_accounts_ctl
ffx component explore $M -l namespace \
  --tools fuchsia-pkg://fuchsia.com/camellia_accounts_ctl \
  -c "accounts-ctl create-first Me 'a long passphrase here'"
ffx component explore $M -l namespace \
  --tools fuchsia-pkg://fuchsia.com/camellia_accounts_ctl \
  -c "accounts-ctl login Me 'a long passphrase here'"
```

Apps only run for a logged-in user.

**3. Use the desktop.** Start apps from the launcher (`Mod+Enter`) or the
dock. `Mod` is **Left Alt** or **Super**. On the emulator use Left Alt,
because Right Alt is AltGr and the host keeps `Alt+Tab`.

| Keys | Action |
|---|---|
| `Mod+Enter` | launcher |
| `Mod+Left` / `Right` / `Up` / `Down` | focus left / right / up / down (tiling mode); snap left / right (floating mode) |
| `Mod+Shift+Left` / `Right` / `Up` / `Down` | swap with the window left / right / up / down (tiling mode) |
| `Mod+Tab`, `Mod+A` | next window (`Shift`: previous) |
| `Mod+Shift+F` / `Mod+F` | maximize or restore / fullscreen |
| `Mod+M` / `Mod+Shift+M` / `Mod+H` | minimize / restore last minimized / hide (instant) |
| `Mod+Space` / `Mod+Shift+Space` | toggle tiling mode / cycle keyboard layout |
| `Mod+1`..`9` / `Mod+Shift+1`..`9` | switch to / move the window to workspace 1–9 |
| `Mod+Q` / `Mod+R` / `Mod+G` | close / resize mode / grab mode |
| `Mod+Escape` | lock the screen |
| `Mod+Shift+Escape` | System Monitor |

The bindings are settings, changeable per account; see
[camellia_wm/README.md](camellia_wm/README.md).

**4. Launch apps through the launcher.** The launcher, the dock and Open
With all launch through the app host (`camellia_app_host`), the one launch
path. It gives the app what the logged-in account allowed it (media folders,
the network, running web content), the GPU if the app declares it, its own storage, and brings an
already-running app forward instead of starting a second copy. To launch
from the host, script the launcher, as the tests do:

```bash
ffx component explore core/ui --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
  -c "wm-ctl input 'chord Mod+Enter; type play; key Enter'"
```

`ffx session add` also starts an app, but **without its permissions or
GPU access**. The app host forwards such a proposal to the user's
`element_manager` as is and strips any grants it carries, so nothing outside
the app host can grant an app access. Use it only to try a component in
isolation, and always name the element by the app id, or it gets a fresh,
separate storage each time:

```bash
ffx session add --name org.camelliadesktop.CosmicHello \
  fuchsia-pkg://camelliadesktop.org/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm
```

**5. Look inside:**

```bash
ffx log                                                    # system log
ffx inspect show core/session-manager/session:session/camellia_wm   # the window manager's state
```

To script keyboard and mouse input from the host, which helps because the
emulator never reports a held key, use `wm-ctl`:

```bash
ffx component explore core/ui --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
  -c "wm-ctl input 'chord Mod+Shift+F'"
```

See [camellia_wm_ctl/README.md](camellia_wm_ctl/README.md).

---

## 7. Run the tests

One command runs everything, prints one summary, and exits non-zero on any
failure. It needs the emulator running the build you just made, started
the plain way (the stored screenshots were taken with software rendering;
on the host GPU, apps that draw with it differ):

```bash
cd $FUCHSIA_DIR
ffx emu stop                                    # the build and the emulator can exhaust RAM
fx build
ffx emu start --headless --device $FUCHSIA_DIR/local/camellia_emu_large.json
python3 src/camellia/testing/run_all.py
```

It runs four stages:

| Stage | What |
|---|---|
| `host` | the test harness's own tests, on the host |
| `build` | checks the device runs this build (it fails fast otherwise) |
| `unit` | `fx test //src/camellia`: every crate's unit tests, plus on-device end-to-end tests of the real window manager in a hermetic test UI stack |
| `golden` | about 145 scenarios (the opt-in ones below aside) on the live desktop: scripted keys, clicks and drags, waits on what the window manager reports (never on time), and pixel comparisons against stored screenshots |

The `golden` stage takes about 50 minutes on a laptop. Choose stages with `--only`:

```bash
python3 src/camellia/testing/run_all.py --only unit
python3 src/camellia/testing/run_all.py --only matrix       # every theme at scales 1.0, 1.35, 2.0 (~10 min)
python3 src/camellia/testing/run_all.py --only gpu          # GPU rendering on the emulator's software Vulkan
python3 src/camellia/testing/run_all.py --only repository   # Store installs from a throwaway test repository
```

The last three are opt-in. Run `matrix` before changing window chrome,
themes or scaling, and `gpu` before changing the GPU path. `gpu` can
occasionally crash the emulator while a GPU app closes, which is a known
host-side problem.

Set `FUCHSIA_NODENAME` when `ffx target list` shows more than one device.
A failing screenshot leaves the expected, actual and difference images in
`src/camellia/testing/golden/failures/`. The harness is described in
[testing/golden/README.md](testing/golden/README.md).

---

## 8. Day-to-day development

- **Start a new application** with
  `python3 src/camellia/tools/new_app.py org.camelliadesktop.<Name> "<Name>"`
  ([templates/README.md](templates/README.md)).
- **Edit, then rebuild and restart:**

  ```bash
  ffx emu stop && fx build && \
    ffx emu start --headless --device $FUCHSIA_DIR/local/camellia_emu_large.json
  ```

  Camellia is in the system image, so a change reaches the device only
  through a bare `fx build` and an emulator restart. `fx build //src/camellia`
  alone does not update the image, and the device silently keeps the old
  binary. If a change seems to have no effect,
  `python3 src/camellia/testing/run_all.py --only build` tells you whether
  the device runs your build.

- **Single test package:** `fx test camellia_wm_tests`.

- **Changing anything outside `src/camellia`:** edit the live file, then
  record the change in `third_party_patches/` in the same commit. The rule
  and the commands are in
  [third_party_patches/README.md](third_party_patches/README.md).

- **Settings from the command line:** `settings-ctl` reads and changes
  configuration and themes (`ffx component explore
  core/session-manager/session:session/camellia_settings_ctl -l namespace
  --tools fuchsia-pkg://fuchsia.com/camellia_settings_ctl`).

- **New features** follow [DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md):
  a design document in `documentation/`, then the code, a scripted test, and
  a check on the emulator.

- **Updating apps and the system** on the emulator is section 9;
  publishing from a repository with your own keys is
  [camellia_store/README.md](camellia_store/README.md), "Publishing".

---

## 9. Updating apps and the system

Camellia delivers apps and system images as packages from a signed
repository: the Store and `camellia_store` install apps and update them, and
stage system updates behind a "Restart to update" notification. All of it
works on FEMU. This section is the development loop, using the build's own
package repository; publishing from a repository with your own keys is
described in [camellia_store/README.md](camellia_store/README.md),
"Publishing".

**1. Choose the boot.** App updates work on the normal boot, where you can
watch them in the Store. A **system update needs a UEFI boot**: it writes
the new image to a disk partition, and the normal boot has no partitioned
disk (the update fails at `stage`).

The UEFI emulator **has no display**. `--uefi` runs plain QEMU with UEFI
firmware instead of FEMU, and that QEMU has no virtual GPU, so Scenic waits
for a display forever. Camellia still starts and runs normally, but nothing
is drawn: a window would only ever show the boot console. Run it headless
and drive everything from the host, as the steps below do:

```bash
cd $FUCHSIA_DIR
ffx emu stop
ffx emu start --headless --uefi --device local/camellia_emu_large.json \
  --vbmeta-key third_party/android/platform/external/avb/test/data/testkey_atx_psk.pem \
  --vbmeta-key-metadata third_party/android/platform/external/avb/test/data/atx_metadata.bin
ffx target list                     # the target is named fuchsia-5254-...; export FUCHSIA_NODENAME=<it>
```

Without a display, `ffx target screenshot` hangs, and the Store app, the
"Restart to update" notification and the desktop cannot be seen. The
results are checked from the host instead (`store-ctl`, `ffx inspect`,
`run_all.py --only build`, the log). The golden tests run on the normal
boot (section 7).

**2. Serve the build's packages and register them under Camellia's names.**
`fx serve` publishes every package the build makes (the system's under
`fuchsia.com`, the apps' under `camelliadesktop.org`). The device must find
the apps under `camelliadesktop.org`, and the store fetches new versions
under `staging.camelliadesktop.org`:

```bash
fx serve                            # leave it running, in another terminal
ffx target repository register -r workbench-eng-x64-balanced \
  --alias fuchsia.com --alias chromium.org \
  --alias camelliadesktop.org --alias staging.camelliadesktop.org
```

Register again after every emulator start. Then log in: apps are
installed and updated per account. On the UEFI boot that means
`accounts-ctl` from the host (section 6, step 2), since its setup screen
cannot be seen.

`store-ctl` drives the store from the host:

```bash
S=core/session-manager/session:session
ffx component resolve $S/camellia_store_ctl
C="ffx component explore $S/camellia_store_ctl -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_store_ctl"
$C -c "store-ctl catalog"           # what the catalogue offers, and what is installed
```

**3. Update an app.** Raise `version` in the app's `app.ron` (devices
update automatically only to a strictly newer version), rebuild, and check:

```bash
fx build                            # rebuilds the app and the catalogue
$C -c "store-ctl check-updates"     # prints "updated: <package>"
```

The store also checks by itself, a minute after login and every six hours,
and the Store app's Updates page checks when opened. The new version runs
from the app's next launch.

**4. Update the system.** Build the new image, find its update package, and
hand it to the store:

```bash
fx build
ffx repository package list --repo-path out/workbench_eng.x64-balanced/amber-files \
  --full-hash | grep '^update/0 '   # the update package's hash
$C -c "store-ctl system-update fuchsia-pkg://fuchsia.com/update?hash=<hash>"
ffx inspect show $S/camellia_store | grep system_update   # running, then waiting_for_restart
$C -c "store-ctl restart"           # or "Restart now" in the notification
```

The store downloads only the changed files and stages the new image with
the reboot held, then asks. After the restart the device runs the new image
(`run_all.py --only build` passes against the new build), and
`system-update-committer` logs "Committed system.".

---

## 10. Real hardware

> **Not yet fully tested.** The appliance image has run on one laptop so
> far (an Intel Lunar Lake ASUS Vivobook S); the NUC steps have been worked
> through but not yet run end to end as written. Expect to adapt them.
> Development and the test suite run on FEMU.

The primary hardware target is the **Intel NUC11TNHi5** (Iris Xe) at **4K,
60 Hz**. It is x86-64 and runs the same build as the emulator. There are three ways to get Camellia onto a real machine:

- **The appliance image, on most x86-64 PCs:** a USB stick image that boots
  a UEFI machine, with Secure Boot on, into Camellia: Debian underneath
  drives the hardware (GPU, Wi-Fi, audio, touchpad), and the emulator runs
  Camellia fullscreen on the machine's GPU. It leaves the internal disk
  untouched and keeps accounts and files on the stick. It is the easiest
  way to try Camellia on hardware you already have, before Fuchsia itself
  runs there. One command builds it from your build:

  ```bash
  python3 src/camellia/appliance/build_appliance.py --boot-test
  ```

  Then write it to a stick with `dd`. Its boot menu also offers Try
  Camellia (Camellia saves nothing) and, on your own images, a Developer
  mode with ssh for `ffx`. Intel GPUs come first; AMD and Nvidia are
  untested, and a machine without a Vulkan GPU falls back to software
  rendering. It is a very early alpha for trying Camellia, not the way
  forward: Camellia runs inside an emulator, so GPU-rendered apps (above
  all the GPU browser's video) are slow and CPU-rendered ones do better.
  It is tested end to end in QEMU and has run on one Intel Lunar Lake
  laptop. The direction is Fuchsia natively on real hardware, the next two
  routes, with support for more machines over time. See
  [appliance/README.md](appliance/README.md), including `--distributable`
  for an image to give to others.
- **Install Fuchsia on the NUC:** boot the NUC from a USB stick carrying Fuchsia's GBL
  bootloader and flash it over Ethernet. Recipe:
  [documentation/h0a_nuc_bringup.md](documentation/h0a_nuc_bringup.md).
- **Run Fuchsia live from USB on the NUC**, entirely in RAM, leaving the
  internal disk untouched:

  ```bash
  fx list-usb-disks                                          # e.g. /dev/sdX (the whole disk)
  sudo python3 src/camellia/tools/mklive.py --assemble /dev/sdX
  ```

  Then boot the NUC from the stick (Secure Boot and Legacy Boot off). See
  [documentation/h0b_live_usb.md](documentation/h0b_live_usb.md).

On the NUC, the display is driven through the firmware's framebuffer
(`intel-display-nuc11.patch`) until Fuchsia's Intel display driver supports
4K on that GPU.

---

## 11. How it fits together

- **`camellia_session`** is the system session. Its children include the
  window manager (`camellia_wm`), settings, notifications, fonts,
  clipboard, accounts, the app host (the one way an app is launched), the
  Store daemon and a supervisor that restarts the window manager.
- **The user layer** is created when someone logs in and destroyed at
  logout. It holds that person's apps, the files service over their
  encrypted volume, and the file chooser. With nobody logged in no app can
  start.
- **`camellia_wm`** is a Flatland compositor and window manager. It owns
  the pointer (it draws the cursor and re-injects input into apps) and the
  keyboard (hotkeys and layouts). It hosts three kinds of view: windows,
  shell surfaces (panel, dock, launcher, wallpaper) and popups.
- **The shell** (panel, dock, launcher, applets, Settings, Store) is made of
  ordinary libcosmic apps that talk to the window manager over Camellia's
  own FIDL protocols (`fidl/`). Who may call what is decided by capability
  routing, not by runtime checks.
- **Apps** use libcosmic on **`winit_fuchsia_runtime`**, a Fuchsia backend
  for winit and softbuffer, so libcosmic and COSMIC's iced build essentially
  unmodified.

[SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md) has the full design.
[CLAUDE.md](CLAUDE.md) is the condensed engineering orientation (protocols,
design rules, platform pitfalls), written for coding agents and humans
alike.

---

## 12. Repository layout

```
src/camellia/
├── camellia_wm/               window manager and compositor (pure logic in src/layout, src/render)
├── camellia_panel/, camellia_dock/, camellia_launcher/, camellia_bg/, camellia_osd/, camellia_about/
├── camellia_*_applet/         the panel's applets
├── camellia_notifications*/   notification store and toasts
├── camellia_settings/, camellia_settings_app/   settings provider and the Settings app
├── camellia_accounts/, camellia_greeter/        accounts, encrypted volumes, login and lock
├── camellia_files/, camellia_files_service/, camellia_file_chooser/, camellia_edit/
├── camellia_play/, camellia-media-player/       media player app and service
├── camellia_app_host/, camellia_apps/           launching, the app library, permissions
├── camellia_store/, camellia_store_app/, camellia_catalog/   app delivery and Application Store
├── camellia_font_server/, camellia_fonts/, camellia_icons/, camellia_wallpapers/
├── camellia_l10n/, camellia_app_text/, camellia_layouts/   translations: the machinery, app names, keyboard layout names
├── camellia_intl/, camellia_posix_locale/, camellia_zoneinfo/   the live language, an app's locale environment, time zones
├── camellia_monitor/, camellia_monitor_app/     System Monitor
├── camellia_calculator/       the Calculator
├── templates/                 what a new app is made from (tools/new_app.py)
├── camellia_clipboard/, camellia_supervisor/    clipboard and drag data; restarting the window manager
├── camellia_*_ctl/            host-side tools (accounts-ctl, settings-ctl, wm-ctl, store-ctl, ...)
├── winit_fuchsia_runtime/     the app runtime for libcosmic
├── render/, wgpu_fuchsia/     the CPU / GPU build variants of the app stack, and its GPU device
├── session/                   the session manifests
├── fidl/                      Camellia's protocols (camellia.window, .settings, .accounts, ...)
├── camellia_e2e_tests/, testing/   end-to-end tests, goldens, run_all.py
├── appliance/                 the appliance image: Debian + the emulator on a USB stick
├── tools/                     live-USB builder, the emulator's host GPU layer, code generators
├── third_party_patches/       everything Camellia changes outside src/camellia
├── documentation/             one design document per task
├── iced_fuchsia/, hello_world_app/, cosmic_*_app/   iced 0.14 backend and demo apps
├── camellia_browser/          Demo: Camellia Browser, CPU and GPU builds: a toolbar over Chromium's WebEngine
├── u0_volume_probe/, shell_probe/, shell_stub/      historical spike probe, dev probe, test fixture
├── base_packages.gni          what goes into the system image
└── BUILD.gn                   group("camellia") and group("tests")
```

---

## 13. Troubleshooting

| Problem | Fix |
|---|---|
| A change has no effect on the device | Rebuild with a bare `fx build` and restart the emulator; check with `run_all.py --only build`. |
| `fx sync-to` refuses: uncommitted changes | Sync before applying Camellia's patches; to re-sync a patched tree, see "Moving to a new Fuchsia release" in [third_party_patches/README.md](third_party_patches/README.md). |
| A patch fails in section 4 | The tree is not at F33, or a patch was already applied. Check `git -C $FUCHSIA_DIR log -1` and `git status`. |
| `sync-submodules.sh` reports DRIFT | The submodules are not at their recorded revisions: `git -C src/camellia submodule update --init --recursive`. |
| `fx test //src/camellia` finds nothing | The build lacks `--with //src/camellia:tests`. |
| No app starts | Nobody is logged in: log in at the greeter or with `accounts-ctl login`. |
| Keys or chords do nothing on the emulator | Use Left Alt as `Mod`. If a modifier seems stuck after you switch away from the emulator window, click into it again, or script input with `wm-ctl`. |
| `ffx component explore ... -c` fails with `NOT_FOUND` | Add `-l namespace`, so the tool sees the component's services. |
| "rendering with tiny-skia: ... SwiftShader" warning | Expected on the plain emulator: apps skip software Vulkan and draw on the CPU (the browser's GPU build still draws its pages with it). On the host GPU (section 6) they use the GPU. |
| `ffx emu start --gpu host` crash-loops or garbles apps on an Intel host | Use `run_femu_gpu_host.sh` (section 6), which loads the Vulkan layer that fixes both. |
| The emulator dies while a GPU app closes | A known problem with the host's software Vulkan; run `--only gpu` again. |
| Out of memory during a build | Stop the emulator first (`ffx emu stop`). |
| A system update fails at `stage` (`fail_stage`) | The emulator was not started with `--uefi` (section 9). |
| The UEFI emulator's window shows only boot text, no desktop | Expected: it has no display (section 9). Camellia is running; drive it from the host, or use the normal boot to see the desktop. |
| An update fails at `fetch` (`fail_fetch`), `RepositoryNotFound` in the log | The build repository is not registered under `camelliadesktop.org` and `staging.camelliadesktop.org` (section 9, step 2). |

---

## 14. Further reading

| Document | What |
|---|---|
| [SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md) | architecture, protocols, rendering, licensing |
| [CLAUDE.md](CLAUDE.md) | engineering orientation: topology, protocols, design rules, platform pitfalls |
| [camellia_wm/README.md](camellia_wm/README.md) | the window manager as a user sees it: keys, behaviour, configuration |
| [third_party_patches/README.md](third_party_patches/README.md) | every change outside `src/camellia`, and moving to a new Fuchsia release |
| [DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md) | how a feature is designed, built, tested and checked |
| [ROADMAP.md](ROADMAP.md) | completed work, one design document per task |
| [ROADMAP_WM.md](ROADMAP_WM.md), [ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md) | open work |
| [LIBCOSMIC_FUCHSIA_PLAN.md](LIBCOSMIC_FUCHSIA_PLAN.md), [LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md) | the libcosmic runtime and porting COSMIC apps |
| [CONTRIBUTORS.md](CONTRIBUTORS.md) | who writes Camellia, and the open-source projects it is built on |
| [STYLE.md](STYLE.md) | code style and formatting: Fuchsia's, applied by `tools/format.py` |
| [testing/golden/README.md](testing/golden/README.md) | the screenshot and scenario harness |
| [appliance/README.md](appliance/README.md) | the appliance image: building it, its boot menu, writing a stick |
| [camellia_store/README.md](camellia_store/README.md) | the package repository, publishing, updates |

---

## 15. Contributing and licence

Contributions are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) has what a
change needs (a design document for a feature, its test, a green test run,
signed-off commits under the Developer Certificate of Origin), and
[DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md) the process. Everyone taking
part follows the [code of conduct](CODE_OF_CONDUCT.md). Report security
vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

General questions: **hello@camelliadesktop.org**.

Camellia's own code is BSD-licensed. The Files app and the Text Editor are
built from cosmic-files and cosmic-edit, which are GPL-3.0; libcosmic is
MPL-2.0; the bundled icons and wallpapers are CC-BY-SA. [LICENSE](LICENSE)
explains which licence covers what, and [NOTICE](NOTICE) carries the
attributions.
