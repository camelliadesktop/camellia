# H0b — A live Camellia USB stick (and, later, an installer)

Status: **P0 & P1 implemented and verified on workstation (QEMU + OVMF), 2026-10-25; ready for P2/P3 NUC boot.** Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic H, H0b. Builds on
[h0a_nuc_bringup.md](h0a_nuc_bringup.md) (the standalone image and the GBL
flash recipe) and does **not** block it: H0a's GBL path stays how the NUC gets
its first install.

**The question:** "Can we have a bootable USB stick with Fuchsia on it, either
as a live system or as an installer, the way it used to work?" The short
answer:

- **The old installer was deleted upstream on purpose, twice**, and reviving it
  is the expensive and wrong option (§1, §4 option B).
- **A disk-style live USB is blocked by a security invariant fshost gained
  three weeks ago** (`98acc32255d`, 2026-09-09: removable devices are never the
  system disk). Patching that out works against upstream (§3.1).
- **A RAM-disk live USB needs no platform change at all.** Assembly already
  has the switch (`developer_only_options.netboot_mode`). Gigaboot already
  boots from the disk it was loaded from. fshost already mounts a RAM disk
  carried inside the ZBI. The whole task is one new override plus a
  Camellia-owned script that writes the stick (§5).
- **That same live session is the right base for an installer**, because in
  RAM-disk mode the paver already targets the internal disk and never the
  stick (§3.6, §8). That is H0c, after H0b has run on the NUC.

## 1. History: what existed and why it went

| Date | Commit | Change |
|---|---|---|
| 2022-02-02 | `b925230491f` | A separate `recovery-installer` image. |
| 2022 | `4d7367b5f21`, `b21789c0cbf`, `a40ec3f5215` | A menu state machine, `mkinstaller --new-installer`, and UEFI images. |
| (later) | `7679fb29087` | Verified boot support in the installer. |
| 2024-08-28 | `d488d090fcb` | Every recovery image removed except `recovery-fdr`, the only one with tests. |
| 2025-06-09 | `51a2be124ce` | The NUC guide marks the `recovery-installer` flow broken and points to GBL. |
| 2025-08-12 | `9f44ec4dc6c` | `//src/recovery/system/installer` deleted (1230 lines; "not built in any targets and already broken"). |
| 2026-01-28 | `c3374d95819` | `build/images/installer`, `build/images/flash`, `src/tests/installer` and the installer half of `mkinstaller.py` deleted (637 lines; "broken for a long while"). |

**What the old flow was.** `fx mkinstaller` wrote a USB stick holding an ESP,
a recovery ZBI in `zircon_r`, and the real system's images in partitions typed
`WORKSTATION_INSTALLER_GPT_GUID`. The stick booted into a Carnelian app with a
pink screen and an "Install from USB" menu. That app used the paver to copy
those partitions to the internal disk. **It was never a live system**: you
could not run Fuchsia from the stick, only install from it.

**What survives:**

- `src/recovery/lib/installer`: `find_install_source`, `do_install`, and
  `Partition::pave` / `pave_b` over `fuchsia.paver`.
- `src/recovery/lib/recovery-util-block`.
- `scripts/mkinstaller/mkinstaller.py`: its GPT writer (`cgpt` plus `dd`) is
  intact, but its only image list is `IMAGES_GBL_FASTBOOT_INSTALLER`.
- `recovery-fdr` in `build/images/recovery/BUILD.gn`: the one in-tree
  example of a product whose whole system lives in a RAM disk inside the ZBI.

**Where upstream went instead:** fastboot. A stick carrying only a bootloader
in fastboot mode, with the image flashed from the workstation. That is H0a's
GBL recipe.

## 2. Goals and non-goals

**Goals (H0b):**

1. A USB stick that boots **Camellia** on any EFI x64 machine (the NUC first)
   without writing to its internal disk and without a network.
2. Built from the same tree and the same packages as the standalone image,
   with no out-of-tree change.
3. Safe on a machine that already has Fuchsia installed (the NUC after H0a).

**Non-goals (H0b):**

- Persistence. A live session forgets everything at power-off (§5.5).
- Installing to the internal disk. That is H0c (§8).
- ARM / VIM3. Its boot chain is not UEFI gigaboot.
- Secure Boot. The NUC guide already requires it off.

## 3. Platform facts, verified in source (the five unknowns)

The proposal that came before this document listed five unknowns. All five
are answered here from source. Each one changed the design.

### 3.1 Unknown 1: two Fuchsia disks. **fshost never mounts a USB device as the system.**

`src/storage/fshost/src/matcher.rs`: `FxblobMatcher::match_device` (`:216`),
`FvmMatcher` (`:315`), `GptAllMatcher` (`:367`) and `SystemGptMatcher`
(`:420`) all return `false` when `device.is_removable()` is true.
`device.rs:321-332` and `:383-` define removable broadly: the topological path
contains `usb`, `xhci` or `sdio`, **or** the block device reports
`DeviceFlag::REMOVABLE`, **or** the Driver Framework bus topology says
hot-plug.

This landed in `98acc32255d` (2026-09-09), whose message gives the reason:
*"prevents external removable USB storage devices from spoofing the system GPT
or mounting as system containers during early boot."*

**Consequences:**

- **A disk-style live stick cannot work unmodified.** That means putting the
  product's Fxfs image in a partition on the stick and booting from it. The
  kernel would boot and then fshost would never find a system container.
  Making it work needs an fshost patch against a security invariant three
  weeks old. **Rejected** (§4, option C1).
- **"Which of two Fuchsia disks wins" can never be the stick**, so the
  ambiguity worried about earlier does not exist in either design.

### 3.2 Unknown 2: the sparse Fxfs image. **Moot in RAM-disk mode.**

The product bundle carries only `fxfs.sparse.blk` (500 MB after Epic K fonts and
4K wallpapers). A disk-style stick would have needed it unsparsed. In RAM-disk
mode, assembly puts the **non-sparse** Fxfs image into the ZBI itself:

- `assembled_system.rs:150-180`: `construct_fxfs` returns `image_path`.
- `disk_image_for_zbi` is that path when `mode == FilesystemImageMode::Ramdisk`.

Measured in this build (2026-10-25, 23 base packages):

| Image | Size |
|---|---|
| `fxfs.blk` (2026-10-25 build; 793 MiB on 2026-09-27) | 1000.5 MiB logical (`make_blob_image` `2 * (actual + reserved)`) |
| Of which allocated | 500.2 MiB |
| `fuchsia.zbi` today, without the RAM disk | 28 MiB |

fshost decompresses the RAM disk into a VMO at boot (`ramdisk.rs:43-55`, zstd,
and it **refuses an uncompressed item**). Assembly's ZBI compression handles
that.

### 3.3 Unknown 3: verified boot. **Always enforced, and fine.**

Gigaboot's default ops hard-code the device as locked:
`zircon_boot_ops.cc:162-165`, `VerifiedBootReadIsDeviceLocked` sets
`*out_is_locked = true`. So every boot verifies the ZBI against `vbmeta`, using
the eng permanent attributes baked into the ESP
(`gigaboot_eng_permanent_attributes`).

Assembly emits a `vbmeta` whenever the board declares one, independent of the
image mode (`images_config.rs:389-`). The RAM-disk ZBI and its `vbmeta`
therefore come out of the same build signed with the same key. The vbmeta hash
descriptor covers the whole ZBI, so the hash cost grows with it: a few hundred
MB of SHA-256, about a second. Measure it (§6).

Two side effects:

- **`fastboot boot` is refused on the NUC.** `fastboot.cc:761-765` refuses a
  RAM boot on a locked device, and the device is always locked. That rules out
  a network RAM boot (§4, option D) without a gigaboot change.
- **There is no unlocked path to fall back on.** A stick whose `vbmeta` does
  not match will not boot. That is the right failure; the script must write
  the two as a pair.

### 3.4 Unknown 4: late USB enumeration. **Moot in RAM-disk mode.**

The only thing that reads the stick is the **firmware**, through UEFI block
I/O, before the kernel starts. Once the kernel runs, the system lives in RAM
and nothing touches the stick again. Neither fshost nor pkg-cache waits for a
USB device, because none of them is looking for one (§3.1). **The stick can
be pulled out once Camellia is up.**

What remains is load time: the firmware reads a ZBI of a few hundred MB
through UEFI USB block I/O, typically 20-40 MB/s. Measure it (§6).

### 3.5 Unknown 5: gigaboot without GBL. **It boots its own disk, so it cannot install. That is why it can be a live stick.**

`gpt.cc:483-535`, `FindEfiGptDevice`: gigaboot selects **the disk the running
EFI image was loaded from** (a device-path prefix match). It falls back to a
content search only when nothing matches. Every consumer uses this function:
the boot path (`zircon_boot_ops.cc:23,40,141`), the A/B/R metadata, and
fastboot's `flash` (`fastboot.cc:479,515`).

**Consequences:**

- **Option A without GBL is not viable.** A gigaboot-only stick in fastboot
  mode would flash *the stick*, not the SSD. The TODO at `gpt.cc:480`
  (`fxbug.dev/42159406`) says exactly this. GBL lists block devices and takes
  `gpt/<N>`, which is why upstream's bootstrap needs it. H0a keeps GBL.
- **A gigaboot-only stick boots itself.** Its normal (non-fastboot) path
  loads `zircon_a` and `vbmeta_a` from the stick. That is what a live stick
  needs, using the **default** ESP this build already makes:
  `out/.../fuchsia.esp.blk`, 1 MB, gigaboot, `gigaboot_use_gbl = false`.
  **No Android prebuilt is needed for H0b.**

### 3.6 Found along the way: the paver and the A/B/R metadata

**Gigaboot always does a slotted boot.** `main.cc:181-188` passes
`kZirconBootFlagsNone` or `ForceRecovery`, never `Slotless`. So the stick
needs a `durable_boot` partition. Slot A's tries counter
(`kAbrMaxTriesRemaining`, `lib/abr/flow.c:19`) **decrements on every boot**
unless something marks the slot successful (`flow.c:70`).

**On the live system, nothing can mark the stick's slot successful.** The
paver locates the A/B/R metadata through fshost's *system GPT*
(`paver/gpt.cc:109-157`, `BlockDevices::CreateFromPartitionService`). In
RAM-disk mode that is the **internal disk's** GPT:

- `matcher.rs:73-91`: `FxblobOnRecoveryMatcher` binds the on-disk container
  without mounting its volumes, and `SystemGptMatcher` binds any
  non-removable GPT.
- The stick is excluded by §3.1.

Left alone, a stick would therefore boot A seven times, then B seven times,
then fail with no recovery slot.

**Design consequences** (all used in §5):

1. **Hazard on a machine with Fuchsia on its SSD (O1, resolved in source):**
   in a live session, the paver talks to the **internal SSD's** GPT (`SystemGptMatcher`),
   while `boot_manager.query_current_configuration()` reads `zvb.current_slot`
   from the ZBI that gigaboot booted on the **USB stick** (`abr-client.cc:140-172`).
   - If the stick booted `zircon_a` (`zvb.current_slot=_a`),
     `system-update-committer` (`policy.rs:31-74`) would query Slot A on the
     **internal SSD's** `durable_boot`. If the SSD's Slot A were `Pending`,
     `do_commit` (`commit.rs:10-38`) would overwrite the SSD's `durable_boot`.
     Worse, if the SSD had been updated via `fx ota` to Slot B (leaving Slot A
     marked `Unbootable` on the SSD), `system-update-committer` would fail with
     `PolicyError::CurrentConfigurationUnbootable` and **reboot the NUC every
     5 seconds** (`main.rs:143-165`).
   - **Solution — boot the stick from `zircon_r` (`zvb.current_slot=_r`):**
     when `mklive.py` writes `durable_boot` on the stick with both A and B slots
     marked unbootable (`priority = 0, tries_remaining = 0, successful_boot = 0`),
     gigaboot's `AbrGetBootSlot` (`flow.c:266-305`) returns `kAbrSlotIndexR` on
     every boot without writing to `durable_boot` (`abr_data == abr_data_orig`),
     boots `zircon_r` + `vbmeta_r` with `update_vbmeta = false`
     (`zircon_boot.c:294`), and appends `zvb.current_slot=_r`. When
     `system-update-committer` starts, `PolicyEngine::build` (`policy.rs:46-49`)
     matches `Configuration::Recovery` and immediately returns `State::NoOp`
     (`"System in recovery: skipping health verification and boot metadata updates"`)
     without ever reading or writing the internal SSD's `durable_boot`.
   - **`zircon_a` + `vbmeta_a` are also populated on the stick** as a redundant
     copy of the image.
   - `fx ota` against a live session would still target the SSD while putting
     blobs in RAM; **`fx ota` is unsupported in a live session** — update the
     stick by rewriting it.
2. **The same fact is what makes H0c cheap.** A live session's paver already
   targets the internal disk and refuses the stick. That is exactly the
   installer's write path (§8).

## 4. Options

| | Option | Platform change | Cost | Verdict |
|---|---|---|---|---|
| A | **GBL fastboot stick + `fx flash`** (H0a §2) | none | none (exists) | **Keep for H0a.** It is the supported first-install path; it needs Ethernet plus the Android GBL prebuilt. |
| B | **Revive the deleted recovery installer** | restore ~1,900 lines across `src/recovery/system/installer`, `build/images/installer` and `build/images/flash`, plus the recovery product and `mkinstaller` image lists | high, then ongoing | **Rejected.** Upstream deleted it twice as broken. It would be a Carnelian UI that Camellia does not use, a second product assembly to keep alive, and installer-GUID plumbing nothing else reads. |
| C1 | **Disk-style live stick**: the Fxfs image in a partition on the stick | fshost: drop or relax the removable check (§3.1) | low code, high cost of carrying it | **Rejected.** It reverses a 2026-09-09 security fix in an out-of-tree patch that would be re-blessed on every upgrade. It is also slower (Fxfs over USB) and would want a persistence story. |
| **C2** | **RAM-disk live stick**: the system in the ZBI, the stick read only by firmware | **none** | an override plus one Camellia script | **Chosen for H0b** (§5). |
| D | **Network RAM boot** with `fastboot boot` | gigaboot: report unlocked, or verify RAM boots (`zircon_ramboot.c`) | low code, out of tree | **Rejected for now.** Refused on a locked device (§3.3), it needs the network every boot, and C2 does the same job offline. |
| E | **Live stick + "Install to disk"** | none expected (paver, `src/recovery/lib/installer`) | design doc plus a privileged component | **H0c, after H0b runs on the NUC** (§8). |

## 5. Design: the RAM-disk live stick (H0b)

### 5.1 The image: one more developer override

`fx set` takes **one** `--assembly-override` per assembly (h0a §1). The live
image override in `//local/BUILD.gn` is `camellia_standalone` plus
`developer_only_options.netboot_mode = true`:

```gn
assembly_developer_overrides("camellia_live") {
  developer_only_options = {
    netboot_mode = true    # image_mode = ramdisk; Fxfs goes into the ZBI
  }
  platform = {
    ui = {
      with_synthetic_device_support = true
    }
  }
  product = { session = { url = "...camellia_session.cm" } }
  base_packages = _camellia_base_packages
}
```

Facts it relies on:

- `netboot_mode` sets `image_mode = Ramdisk`
  (`image_assembly_config_builder/src/product_assembly.rs:76-82`). That
  routes the non-sparse Fxfs into the ZBI (`assembled_system.rs:176-180`),
  turns on fshost's `ramdisk_image` (`storage.rs:162`) and selects `null`
  data encryption (`storage.rs:94`; there is nothing to seal in a RAM disk).
- **The `base_packages` list must not be written twice.** Factor it into one
  GN list (`_camellia_base_packages`, 23 packages) in `//local/BUILD.gn` that
  both overrides read. "A new Camellia package must be added by hand" stays
  true once, not twice. The file is out-of-tree, so it is re-blessed to
  `third_party_patches/local-BUILD.gn`. That is the only out-of-tree edit in
  H0b.
- **Build directory:** either switch `product_assembly_overrides_label = "//local:camellia_live"`
  in the existing `out/workbench_eng.x64-balanced` directory (which re-runs
  only the final Bazel product assembly step in ~1 minute without recompiling
  packages) or use a dedicated `out/camellia-live` directory:
  ```bash
  fx --dir out/camellia-live set workbench_eng.x64 --balanced \
    --with //src/camellia \
    --assembly-override=//local:camellia_live \
    --args=rust_cap_lints='"warn"' --cargo-toml-gen
  fx --dir out/camellia-live build
  ```

**RAM budget (NUC, 16 GB):** the decompressed RAM disk is ~1,000.5 MiB (~1.0 GiB).
fshost briefly holds the compressed buffer (~0.45 GiB), the decoded `Vec`
(~1.0 GiB) and the VMO (~1.0 GiB) (`ramdisk.rs:44-51`), about 2.45 GB at peak,
then drops the temporary buffers leaving ~1.0 GiB resident. Comfortable on 16 GB
NUC and 8 GB QEMU.

**Free space in `/data`** is whatever the Fxfs image has left: about 500 MiB
today (`make_blob_image` sizes `fxfs.blk` to `2 * (actual + reserved)` when
`fxfs.size_bytes` is unset on `boards/x64`). That is plenty for settings,
window state and Inspect.

### 5.2 The stick's layout

The stick gets its own GPT, sized to its contents rather than to the NUC's
`gpt.bin`. Its `zircon_r` and `zircon_a` partitions hold a ZBI of ~400-480 MiB,
where the SSD layout gives 128 MiB.

| # | Name | Type | Contents |
|---|---|---|---|
| 1 | `bootloader` | **EFI System Partition** (`C12A7328-...`) | `fuchsia.esp.blk`: gigaboot as `\EFI\BOOT\BOOTX64.EFI` |
| 2 | `zircon_r` | `GPT_ZIRCON_ABR_TYPE_GUID` | the RAM-disk `fuchsia.zbi` (primary live boot slot, §3.6) |
| 3 | `vbmeta_r` | `GPT_VBMETA_ABR_TYPE_GUID` | its `fuchsia.vbmeta` |
| 4 | `zircon_a` | `GPT_ZIRCON_ABR_TYPE_GUID` | a redundant copy of 2 |
| 5 | `vbmeta_a` | `GPT_VBMETA_ABR_TYPE_GUID` | a redundant copy of 3 |
| 6 | `durable_boot` | `GPT_DURABLE_BOOT_TYPE_GUID` | A/B/R metadata: A and B both `priority = 0` (unbootable), so gigaboot always boots `zircon_r` without writing `durable_boot` and passes `zvb.current_slot=_r` (§3.6) |

Notes on the layout:

- **The ESP must use the EFI type GUID**, not the NUC layout's Fuchsia
  `bootloader` GUID (`gen_nuc_gpt.py:24`). A machine's firmware finds a
  removable boot target by the ESP type plus the fallback path, and boots it
  from a "USB first" order with no boot entry to create.
- **`zircon_r` is the active boot slot; `zircon_a` is redundancy.** Booting
  `zircon_r` passes `zvb.current_slot=_r`, which tells `system-update-committer`
  to no-op (`Configuration::Recovery => State::NoOp`) so the NUC's internal SSD
  `durable_boot` is never read, modified, or rebooted over (§3.6). Meanwhile,
  having both A and B at `priority = 0` in the stick's `durable_boot` means
  gigaboot never decrements a tries counter or writes back to the stick.
- **`zircon_a` + `vbmeta_a` carry an identical second copy** of the ZBI and
  VBMeta on the stick.
- **There is no Fxfs partition.** The system is in the ZBI (§3.1).

### 5.3 The tool: `src/camellia/tools/mklive.py`, Camellia-owned

`mkinstaller.py` already has the mechanism: `cgpt` from
`prebuilt/tools/cgpt`, partition creation, `dd` at offsets, USB detection,
unmount and eject. Two ways to use it:

- **Add a `--live` image list to `mkinstaller.py`.** That is an out-of-tree
  edit, blessed and re-applied on every upgrade, to a file upstream rewrote
  eight months ago.
- **A Camellia script** that copies the ~150 lines it needs. **Chosen**, for
  two reasons:
  1. The out-of-tree budget is for changes that cannot live anywhere else, and
     this one can.
  2. The stick layout is ours (§5.2, including the pre-configured `durable_boot`,
     which `mkinstaller` never wrote), so the tool should be too.

It stays **pure stdlib**, B8's rule: a tool that needs a `pip install` first
is one nobody runs.

The A/B/R metadata is a 32-byte `AbrData`
(`src/firmware/lib/abr/include/lib/abr/data.h`): magic `"\0AB0"`, version 2.3,
two 4-byte slot records, one-shot flags, and a **big-endian** CRC-32 over the
first 28 bytes (`flow.c:65`). It lives at offset 0 of `durable_boot`
(`zircon_boot.c:57`). `AbrCrc32` is a sysdep, and gigaboot implements it as
zlib's `crc32(0, ...)` (`gigaboot/src/abr.c:8`), so Python's `zlib.crc32` is
the same function. The encoder gets a host unit test that round-trips through
the layout `libabr_test.cc` builds.

Interface:

```bash
fx list-usb-disks
python3 src/camellia/tools/mklive.py --build-dir out/camellia-live /dev/sdX
python3 src/camellia/tools/mklive.py --build-dir out/camellia-live -o live.img   # a file, for §7 P1
```

**Safety rules**, carried over from `mkinstaller`:

- Refuse a non-USB target unless `-f` is given.
- Refuse a mounted target.
- Check the ZBI is a RAM-disk ZBI. It must contain a `STORAGE_RAMDISK` item;
  a partition-mode ZBI would boot a kernel that never finds a system.
- Print the image sizes and the target's identity before writing.
- Write `vbmeta` and the ZBI from the **same** build directory, or not at all
  (§3.3).

### 5.4 Boot flow

1. The firmware boots `\EFI\BOOT\BOOTX64.EFI` from the stick's ESP. That is
   gigaboot, without GBL.
2. Gigaboot's `FindEfiGptDevice` matches the stick (§3.5). It reads
   `durable_boot`, sees A and B unbootable (`priority = 0`), selects slot R
   (`kAbrSlotIndexR`), and writes nothing back to the stick.
3. `LoadAndBoot` reads `zircon_r`, verifies it against `vbmeta_r` with the
   eng attributes (§3.3), appends `zvb.current_slot=_r` and starts the kernel.
4. fshost finds the `STORAGE_RAMDISK` item, decompresses it and mounts it as
   the system Fxfs. It formats `data` in it on first use.
   - It binds the SSD's GPT, if any, as the *system GPT*, without mounting
     its volumes (§3.6).
   - `system-update-committer` sees `zvb.current_slot=_r`
     (`Configuration::Recovery`) and no-ops without touching the SSD's
     `durable_boot`.
   - The stick, being removable, is ignored (§3.1).
5. Session manager starts `camellia_session` from base. **The stick can now
   be removed.**

### 5.5 What "live" means here

- **Nothing persists.** Settings (`camellia_settings`), window state, the
  keyboard layout and notifications history are all gone at power-off. That
  is the correct default for a demo stick. Persistence would need a writable
  partition on a removable device, which §3.1 forbids, so it belongs to a
  later decision, not to H0b.
- **The internal disk is never mounted.** At most it is *bound* as the system
  GPT, which is how the paver can see it (§3.6, O1).
- **Networking, `ffx` and Inspect work as usual**, so a live stick is also a
  way to put the H0 measurements on a second machine without flashing it.
  The exception is `fx ota` (§3.6).

### 5.6 Operator guide: recreating the live image and creating a USB stick

All commands below run from `$FUCHSIA_DIR`.

#### A. Recreating the live image after Camellia code changes

Because all packages are already compiled in `out/workbench_eng.x64-balanced`,
recreating the live RAM-disk bundle only needs to recompile changed
`//src/camellia` targets and re-run product assembly with
`//local:camellia_live` (~1 minute incrementally, vs. ~2 hours for a cold
separate build directory).

**Option 1 — One command (`--assemble`, recommended):**

`mklive.py --assemble` temporarily switches `args.gn` in the active build
directory to `//local:camellia_live`, runs
`fx build //src/camellia //products/workbench:workbench_eng.x64 //src/firmware/gigaboot/cpp:fuchsia`,
copies the resulting RAM-disk bundle (`fuchsia.esp.blk`, `fuchsia.zbi`,
`fuchsia.vbmeta`, `product_bundles.json`, `product_bundle.json`) into
`out/camellia-live/`, restores `args.gn` back to `//local:camellia_standalone`,
and then writes the output image or USB stick:

```bash
# Rebuild Camellia + live ZBI and write out/camellia-live.usb.img:
python3 src/camellia/tools/mklive.py --assemble -f -o out/camellia-live.usb.img

# Or rebuild and flash directly to a USB stick in one step:
python3 src/camellia/tools/mklive.py --assemble /dev/sdX
```

If you add a **new package** to Camellia that is launched by absolute URL,
add its package label to `camellia_base_packages` in
`//src/camellia/base_packages.gni` before running `--assemble`.

**Option 2 — Manual step-by-step (dedicated `out/camellia-live` build dir):**

If you prefer a standalone `out/camellia-live` GN/Ninja build directory:

```bash
fx --dir out/camellia-live set workbench_eng.x64 --balanced \
  --with //src/camellia \
  --assembly-override=//local:camellia_live \
  --args=rust_cap_lints='"warn"' --cargo-toml-gen
fx --dir out/camellia-live build //src/camellia //products/workbench:workbench_eng.x64 //src/firmware/gigaboot/cpp:fuchsia
python3 src/camellia/tools/mklive.py --build-dir out/camellia-live -f -o out/camellia-live.usb.img
```

#### B. Creating the bootable USB stick

1. **Insert the USB stick and identify its block device** (`/dev/sdX`, the
   whole disk, not a partition like `/dev/sdX1`):
   ```bash
   fx list-usb-disks
   lsblk -d -o NAME,SIZE,MODEL,TRAN,RM
   ```
2. **Unmount any auto-mounted partitions** on the stick:
   ```bash
   sudo umount /dev/sdX?* 2>/dev/null || true
   ```
3. **Write the live stick** using either `mklive.py` directly or `dd` from
   `out/camellia-live.usb.img`:
   ```bash
   # Direct via mklive.py (validates ZBI STORAGE_RAMDISK, VBMeta, and USBremovable status):
   sudo python3 src/camellia/tools/mklive.py --build-dir out/camellia-live /dev/sdX

   # Or from the generated raw image file (out/camellia-live.usb.img):
   python3 src/camellia/tools/mklive.py --build-dir out/camellia-live -f -o out/camellia-live.usb.img
   sudo dd if=out/camellia-live.usb.img of=/dev/sdX bs=4M status=progress conv=fsync
   ```
   To inspect the planned GPT layout and ZBI sizes without writing anything:
   ```bash
   python3 src/camellia/tools/mklive.py --build-dir out/camellia-live --dry-run
   ```

#### C. Booting on the Intel NUC

1. In NUC Visual BIOS (`F2` at power-on):
   - **Security → Secure Boot**: **Disabled**
   - **Boot → Boot Priority → Legacy Boot**: **Disabled** (UEFI only)
   - **Boot → Boot Priority**: check **Boot USB Devices First** (or press
     `F10` at power-on to pick the USB UEFI device from the one-time boot menu).
2. Insert the USB stick and power on the NUC.
3. Gigaboot loads from `\EFI\BOOT\BOOTX64.EFI`, waits 2 s at the fastboot
   prompt, verifies and loads `zircon_r` (`510.8 MiB`) into RAM, and boots
   Zircon with `zvb.current_slot=_r`.
4. `fshost` decompresses the `STORAGE_RAMDISK` into a `1,000.4 MiB` Fxfs VMO
   in RAM (`~500 MiB` free in `/data`), and `session_manager` launches
   `camellia_session`.
5. Once the Camellia desktop is up, **the USB stick is no longer read and can
   be unplugged**. The internal SSD is never mounted or modified.

#### D. Booting the USB image locally under QEMU + OVMF (P1)

To test `out/camellia-live.usb.img` on the workstation as a real XHCI USB disk
before plugging into hardware:

```bash
cp prebuilt/third_party/edk2/qemu-x64/OVMF_VARS.fd /tmp/OVMF_VARS.fd
prebuilt/third_party/qemu/linux-x64/bin/qemu-system-x86_64 \
  -machine q35,accel=kvm -cpu host -m 8192 -smp 4 \
  -drive if=pflash,format=raw,readonly=on,file=prebuilt/third_party/edk2/qemu-x64/OVMF_CODE.fd \
  -drive if=pflash,format=raw,file=/tmp/OVMF_VARS.fd \
  -device qemu-xhci,id=xhci \
  -drive if=none,id=stick,format=raw,file=out/camellia-live.usb.img \
  -device usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=1 \
  -serial stdio
```

### 5.7 NUC11TNHi5 (`8086:9a49`) 4K Display Bring-Up: `intel-display` Bugs, Fix, and Next Steps

#### A. What happened on first physical NUC11TNHi5 boot (P2)

Booting the live USB stick on the target **Intel NUC11TNHi5** (`SBNUC11TNHi5000`,
Tiger Lake UP3 Core i5-1135G7, Iris Xe Graphics PCI ID `8086:9a49`) connected
to a **4K (3840x2160) Dell monitor** produced the expected Gigaboot sequence:

1. `zircon_boot: ABR: loading kernel from zircon_r...`
2. `zircon_boot: slot: _r successfully verified.`
3. `zircon_boot: Successfully loaded slot: zircon_r`
4. Cross-platform ACPI table probes from `src/firmware/gigaboot/cpp/boot_zbi_items.cc`
   (`AddUartDriver: no spcr`, `GetGicDriver: ...`, `AddMadtItems: no gic cfg`,
   `AddPsciDriver: no psci`, `AddArmTimerDriver: no gtdt` — normal on x86_64).
5. `Booting zircon`

Immediately after `Booting zircon`, the monitor lost video sync (**"No Signal"**)
over **both** an HDMI-to-HDMI cable and a USB-C-to-USB-C cable.

#### B. Root cause: four Tiger Lake / 4K bugs in `//src/graphics/display/drivers/intel-display`

When `intel-display.cm` binds to PCI ID `8086:9a49`, it first tears down the
display mode that the NUC's UEFI GOP BIOS initialized (`BringUpDisplayEngine()`
resets all pipes at `intel-display.cc:399-401`, and `InitDisplays()` resets all
DDIs via `ResetDdi()` at `intel-display.cc:653-673`), immediately dropping the
video signal. When `scene_manager` then asks `intel-display` to modeset the
monitor's preferred **3840x2160 @ 60 Hz** timing (`pixel_clock_hz` = `533.25 MHz`
CVT-RB or `594 MHz` CEA-861), reconfiguration fails due to four driver bugs:

1. **Bug 1 — Core Display Clock (`CDCLK`) hardcoded to `307.2 MHz` and 1 px/clk limit (breaks 4K on both USB-C and HDMI):**
   - `Controller::BringUpDisplayEngine()` (`intel-display.cc:312-318`) hardcodes
     Tiger Lake's `CDCLK` to its minimum frequency: **`307,200 kHz` (307.2 MHz)**.
   - `Controller::CheckDisplayLimits()` (`intel-display.cc:1417-1442`) assumes
     1 pixel per `CDCLK` (`max_pipe_pixel_rate_hz = 307,200,000`), even though
     Tiger Lake pipes process **2 pixels per `CDCLK` (`614.4 MHz`)** and support
     up to `652.8 MHz` `CDCLK` (which isn't even listed in the `cd_freq_khz`
     `if/else` chain; setting it would hit `ZX_ASSERT(false)` at line 1434).
   - Because `max_pipe_pixel_rate_hz (307.2 MHz) < pixel_clock_hz (533–594 MHz)`,
     `CheckDisplayLimits()` **rejects every 4K@60Hz mode on Tiger Lake**.
2. **Bug 2 — 4-lane DisplayPort artificially throttled to 2700 Mbps/lane (breaks 4K over USB-C / DP):**
   - `DpDisplay::InitDdi()` (`dp-display.cc:1439-1441`) clamps 4-lane DisplayPort
     links to HBR (`2700 Mbps/lane`):
     ```cpp
     if (dp_lane_count_ == 4) {
       lane_link_rate_mbps = std::min(2700u, lane_link_rate_mbps);
     }
     ```
   - At `2700 Mbps x 4 lanes` (or `5400 Mbps x 2 lanes` in USB-C multifunction
     mode), `DpDisplay::CheckPixelRate()` (`dp-display.cc:1887-1892`) computes
     `max_pixel_rate_hz = (bit_rate * 8/10) / 24 = 360,000,000 Hz` (**360 MHz**),
     again rejecting 4K@60Hz (`533–594 MHz`).
   - Additionally, `DpllManagerTigerLake::LoadStateForTypeCDdi()` (`dpll.cc:1060`)
     casts `valid_dp_bit_rate_khz / 2` (`810,000`–`4,050,000` kHz) to **`int16_t`**,
     overflowing and corrupting the loaded DPLL clock state.
3. **Bug 3 — HDMI pixel clock capped at 300 MHz + Kaby Lake DPLL check (breaks 4K over HDMI):**
   - `HdmiDisplay::CheckPixelRate()` (`hdmi-display.cc:305-316`) rejects any
     HDMI pixel clock above **`300,000,000 Hz` (300 MHz, HDMI 1.4)** and calls
     `CreateDpllOscillatorConfigKabyLake()` instead of the Tiger Lake DPLL helper.
4. **Bug 4 — Unimplemented Tiger Lake HDMI PHY / Type-C HDMI DPLL (breaks HDMI on Tiger Lake):**
   - `DekelPllTigerLake::EnableHdmi()` (`dpll.cc:656-660`) is unimplemented
     (`// TODO(https://fxbug.dev/42060757): Support HDMI on Type-C` -> returns
     `false`).
   - `HdmiDisplay::PipeConfigEpilogue()` (`hdmi-display.cc:256-283`) writes
     Skylake/Kaby Lake `DDI_BUF_TRANS` registers (`0x64E00` / `0x6C00C`) instead
     of Tiger Lake Combo PHY transmitter registers (`PORT_TX_DW*`).

Because `scene_manager` only attempts the monitor's first preferred mode
(`preferred_modes[0]`, 4K@60Hz) and does not fall back to 1080p when
`CheckConfiguration()` rejects it, the DDI remains powered off after `ResetDdi()`.

#### C. Applied Fix: Route `0x9a49` to `framebuffer-intel-display`

Fuchsia ships a second Intel display driver in `boards/x64` `bootfs`:
`//src/graphics/display/drivers/framebuffer-intel-display`
(`framebuffer-intel-display.cm`), Fuchsia's equivalent of Linux's
`simpledrm`/`efifb`. It already binds to all Intel GPUs *not* claimed by
`intel-display.bind`.

Instead of resetting the Tiger Lake display engine, `framebuffer-intel-display`
keeps the UEFI GOP display mode initialized by the NUC11 BIOS active (which
properly trains 4K@60Hz over both HDMI 2.0b and USB-C DP Alt Mode / Thunderbolt)
and exposes PCI BAR 2 (`ZBI_TYPE_FRAMEBUFFER`) to Scenic/Flatland with a 60 Hz
vsync timer.

We moved PCI DID `0x9a49` from
`src/graphics/display/drivers/intel-display/meta/intel-display.bind` to
`src/graphics/display/drivers/framebuffer-intel-display/meta/framebuffer-intel-display.bind`
(blessed in `src/camellia/third_party_patches/intel-display-nuc11.patch`):

- **Pros:** Zero hardware modeset teardown after `Booting zircon`; supports
  4K@60Hz over both HDMI and USB-C out-of-the-box using Intel's vendor-validated
  UEFI GOP firmware.
- **Tradeoffs:** Fixed to the resolution negotiated by the BIOS at boot (the
  monitor must be plugged in before power-on; no runtime hotplug or resolution
  switching), and single-plane linear BAR 2 scanout with software 60 Hz vsync.

#### D. Next Steps for Native `intel-display` Tiger Lake 4K Support (Future Work)

Once the NUC is booted into Camellia on `framebuffer-intel-display` and
networking / `ffx log` is active so driver telemetry can be inspected live,
native `intel-display` 4K support over USB-C DisplayPort can be restored by:

1. **Fixing Tiger Lake `CDCLK` and pipe pixel rate (`intel-display.cc`):**
   Account for Tiger Lake's 2 pixels-per-`CDCLK` throughput (`614.4 MHz` at
   `307.2 MHz` `CDCLK`) in `Controller::CheckDisplayLimits()`, and add Tiger Lake's
   `307.2` / `326.4` / `552.0` / `652.8 MHz` frequencies to the `cd_freq_khz`
   table.
2. **Allowing 5.4 Gbps (HBR2) on 4-lane DisplayPort (`dp-display.cc`):**
   Remove or raise the `std::min(2700u, lane_link_rate_mbps)` cap in
   `DpDisplay::InitDdi()` (`dp-display.cc:1440`) so 4-lane HBR2 (`5400 Mbps`,
   `720 MHz` max pixel clock) is permitted for 4K@60Hz, and fix the `int16_t`
   cast in `DpllManagerTigerLake::LoadStateForTypeCDdi()` (`dpll.cc:1060`) to
   `int32_t`.
3. **Mode fallback in `scene_manager` / `intel-display`:**
   Filter out timings from `CreateAddedDisplayInfo()` that fail
   `CheckPixelRate()` so `preferred_modes[0]` is always a mode the driver and
   link can actually sustain.

### 5.8 NUC11 Second Boot Findings, SSH `authorized_keys` Provisioning, and Host Ethernet Debugging

#### A. What happened on the second physical NUC11TNHi5 boot (P2)

With `0x9a49` routed to `framebuffer-intel-display.cm`, the NUC11TNHi5 booted
into the **4K Camellia desktop** (panel and dock rendered cleanly on the Dell 4K
monitor). Four additional observations were recorded during this run:

1. **Ethernet (`igc.cm`) + mDNS discovery worked out-of-the-box:**
   Connecting an Ethernet cable directly between the NUC11's Intel I225-V 2.5GbE
   port and the Linux host (`enp87s0`) and activating a link-local profile
   (`nmcli connection up nuc-direct`) immediately discovered the NUC in
   `ffx target list` (`fuchsia-4821-0b5f-3fa3` at `fe80::...%enp87s0`).
2. **SSH / `ffx log` failed with `Permission denied (publickey)` (`RCS: N`):**
   `fx build` produces a generic `fuchsia.zbi` without developer SSH keys.
   Normally `ffx emu start` or `ffx target flash` injects
   `~/.ssh/fuchsia_authorized_keys` at launch/flash time. Because `mklive.py`
   wrote the raw ZBI directly to USB, `sshd-host` logged
   `No keys were passed from the bootloader on this boot` and `/data/ssh/authorized_keys`
   was absent, causing `sshd` and `remote-control` to reject host connections.
3. **Why the panel clock applet (`camellia_clock_applet`) did not advance while offline:**
   `camellia_clock_applet` (`camellia_clock_applet/src/time_source.rs:48`) reads
   `SystemTime::now()` (Zircon's userspace UTC clock). On Fuchsia, the userspace
   UTC clock starts **stopped at the build's backstop timestamp** (`rate = 0`)
   until `timekeeper` starts it after synchronizing with a time source (HTTPS
   reachability or RTC). When booted offline without an active time source,
   `SystemTime::now()` returns the fixed backstop time on every 60-second timer
   tick even though the applet's async loop is running normally.
4. **USB keyboard/mouse unresponsive + ~5-minute switch to `virtcon` and reboot:**
   The connected USB keyboard and mouse did not respond, and after ~5 minutes on
   the Camellia desktop, the screen switched to the Fuchsia Virtual Console
   (`virtcon`, text display with the Fuchsia logo) and the NUC rebooted. Capturing
   `ffx log` over Ethernet from boot through the 5-minute mark is the next step
   to identify the exact USB/HID enumeration status and the component/watchdog
   that triggered the reboot.

#### B. Applied Fix: Automatic `ssh.authorized_keys` ZBI Provisioning in `mklive.py`

In Fuchsia (`src/developer/sshd-host/authorized_keys.cc:32-91`), `sshd-host`
calls `fuchsia.boot.Items/GetBootloaderFile` for `"ssh.authorized_keys"` at
startup. When a `ZBI_TYPE_BOOTLOADER_FILE` (`0x4c465442`, `'BTFL'`) item with
filename `"ssh.authorized_keys"` is present in the ZBI, `sshd-host` creates
`/data/ssh/authorized_keys` inside the RAM-disk `/data` on every boot — which
satisfies **both** `sshd` (port 22) and `remote-control` (`RCS`, which reads
`/data/ssh/authorized_keys`).

`tools/mklive.py` now automatically:
1. Locates `~/.ssh/fuchsia_authorized_keys` (or `--ssh-keys PATH`; disable with
   `--no-ssh-keys`).
2. Idempotently appends or updates a `ZBI_TYPE_BOOTLOADER_FILE` item for
   `"ssh.authorized_keys"` in `fuchsia.zbi` (`inject_ssh_authorized_keys_into_zbi`).
3. Re-signs `fuchsia.vbmeta` against the updated `fuchsia.zbi` using
   `third_party/android/platform/external/avb/avbtool.py` and the board's ATX
   signing key (`resign_vbmeta_for_zbi`).

#### C. Host Ethernet Debugging Instructions

1. **Bring up the direct Ethernet link on the Linux host (`enp87s0`):**
   ```bash
   # One-time creation (if not already created):
   nmcli connection add type ethernet ifname enp87s0 con-name nuc-direct \
     ipv4.method link-local ipv6.method link-local 2>/dev/null || true

   # Activate the link-local connection:
   nmcli connection up nuc-direct
   ip -br addr show dev enp87s0
   ```
2. **Verify `ffx` discovery and `RCS: Y`:**
   ```bash
   ffx target list
   ```
3. **Stream live logs from boot (keep running to capture USB/HID and any 5-min reboot):**
   ```bash
   ffx log | tee /tmp/nuc-boot.log
   ```
4. **Inspect USB / xHCI / HID devices and Input Pipeline state:**
   ```bash
   ffx log --dump | grep -E -i "xhci|usb|hid|input|watchdog|reboot|panic|crash"
   ffx driver list-devices -v
   ffx target ssh lsusb
   ffx target ssh print-input-report devices
   ```

## 6. Open items to measure (none of them blocks writing the code)

- **O1 (settled in source and verified in P1, 2026-10-25):** `system-update-committer`
  (`policy.rs:31-74`) checks `boot_manager.query_current_configuration()`,
  which reads `zvb.current_slot` from the booted ZBI (`abr-client.cc:154-169`).
  By booting `zircon_r` (`zvb.current_slot=_r`), `PolicyEngine::build` takes
  the `Configuration::Recovery => Ok(Self::NoOp)` branch (`policy.rs:46-49`)
  and never reads or writes the internal SSD's `durable_boot`. Verified in P1
  under QEMU + OVMF with a second Fuchsia-partitioned virtio disk attached
  (whose Slot A was marked `Unbootable` and Slot B `Pending`): both the
  internal SSD image and the USB stick's `durable_boot` remained 100%
  byte-for-byte identical after booting Camellia and holding past the
  committer's 5 s timer.
- **O2 (measured in P0, 2026-10-25):** `fuchsia.zbi` is **510.8 MiB**
  (`535,582,800` bytes), containing a `ZBI_TYPE_STORAGE_RAMDISK` item with
  `ZBI_FLAGS_STORAGE_COMPRESSED` set (`482.8 MiB` compressed -> `1,000.4 MiB` /
  `1,048,985,600` bytes logical Fxfs: `500.1 MiB` used, `500.3 MiB` free for
  `/data`). Total two-slot (`zircon_r` + `zircon_a`) USB image size is
  **1.1 GiB** (`1,139,559,424` bytes).
- **O3:** time from power-on to the Camellia desktop. Under QEMU + OVMF (KVM),
  Gigaboot starts at 2.0 s, verifies and loads `zircon_r` by 6.0 s, `fshost`
  decompresses the 482.8 MiB `STORAGE_RAMDISK` in **1.50 s** (`0.151s` ->
  `1.649s` kernel time), and Scenic/Camellia connects to the display at
  `1.91s` kernel time (~8.5 s wall-clock). Measure USB 3.0 block read time on
  the NUC in P2.
- **O4 (verified in P1, 2026-10-25):** Gigaboot, physboot, Zircon, and `fshost`
  handle the 510.8 MiB ZBI / 1,000.4 MiB RAM disk cleanly with zero errors.
- **O5:** NUC firmware specifics: is "Boot USB Devices First" enough without
  a boot entry, and does the GPT-on-USB layout get enumerated? Expect yes;
  confirm on the box in P2.

## 7. Plan (DEVELOPMENT_RECIPE phases)

- **P0, build (DONE, 2026-10-25).** Added `camellia_live` (and factored out
  `_camellia_base_packages`), blessed `local-BUILD.gn`, built the RAM-disk
  product bundle into `out/camellia-live`, and verified O2 (`510.8 MiB` ZBI,
  `482.8 MiB` compressed `STORAGE_RAMDISK` -> `1000.4 MiB` logical Fxfs).
- **P1, workstation boot, before any hardware (DONE, 2026-10-25).**
  `mklive.py -f -o out/camellia-live.usb.img` (`1.1 GiB`), booted as an XHCI
  USB disk under prebuilt QEMU + OVMF with a Fuchsia-partitioned internal
  virtio SSD attached:
  ```
  -drive if=none,id=stick,format=raw,file=out/camellia-live.usb.img -device qemu-xhci,id=xhci -device usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=1
  ```
  Confirmed ESP boot, Gigaboot self-selection, verified boot of `zircon_r`
  (`CMDLINE zvb.current_slot=_r`), 1.50 s zstd RAM-disk decompression, Fxfs
  mount (`used=524431360`, `free=524554240`), zero process crashes, and
  byte-for-byte unchanged SHA-256 on both the internal SSD image and the USB
  stick's `durable_boot`.
- **P2, the NUC with an empty SSD**, before H0a's install. Boot to Camellia,
  pull the stick, and confirm the session survives. Measure O3. Confirm O5.
- **P3, the NUC after H0a has installed Fuchsia.** O1 is settled. Boot the
  stick, then confirm the SSD install still boots unchanged afterwards.
- **Unit tests (DONE, 2026-10-25):** `src/camellia/tools/test_mklive.py`
  (9 host tests running in 12 ms: `mkinstaller.py` golden ABR vector, 25-boot
  zero-mutation simulation, CRC/magic rejection, ZBI `STORAGE_RAMDISK`
  inspection, GPT alignment/layout, end-to-end `cgpt` image creation, and
  mount detection).

**Acceptance:**

- One command writes a stick from `out/camellia-live`.
- The stick boots Camellia on the NUC with no network, and keeps running
  after the stick is pulled.
- Twenty consecutive boots still boot (the ABR pre-mark).
- An SSD Fuchsia install is byte-identical in its GPT and `durable_boot`
  after a live session (O1).

## 8. Afterwards: the installer (H0c, sketch only)

The live session is the installer's base, which reverses the old design's
order: there, the installer was a separate recovery product that happened to
boot from USB.

- **The write path exists.** In a live session the paver already targets the
  internal disk (§3.6). The paver also re-initialises a GPT on a blank disk
  for a recovery-style product (`paver/gpt.cc:141-149`, "only works on
  recovery builds" — check whether a `netboot_mode` image counts).
  `src/recovery/lib/installer`'s `do_install` and `pave_b` are the surviving
  half of the old installer and can be reused.
- **The stick must then carry two flavours:** the RAM-disk ZBI to boot from,
  and the *partition-mode* images to install (`fuchsia.zbi` ≤ 128 MiB for the
  SSD's `zircon_a`, `fuchsia.vbmeta` and `fxfs.sparse.blk`). It would carry
  them in installer-source partitions, which fshost ignores because they are
  removable. That is the stick-layout change H0c adds to §5.2.
- **The UI is Camellia's:** a privileged component offered from `#privileged`,
  the G6 Settings pattern, with a confirmation step that names the target
  disk. It would not be Carnelian.
- **Its own design doc**, once P2 and P3 have shown that a live session
  behaves.
