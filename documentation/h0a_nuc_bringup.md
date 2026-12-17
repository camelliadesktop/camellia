# H0a — Bringing Camellia up on the NUC

Status: **build and recipe ready 2026-09-27; device run pending.** Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) H0a (NUC bring-up), which unblocks H0 (the
4K @ 60 Hz measurements FEMU cannot make).

Target: **Intel NUC11TNHi5** (i5-1135G7, Iris Xe, 16 GB, 256 GB SSD) driving
4K @ 60 Hz. It is x64, so it runs the **same `workbench_eng.x64` product as
FEMU** -- bring-up is a build and flash recipe, not a port.

## 1. What a standalone device needs

FEMU is served: `fx set --with //src/camellia` puts Camellia's packages in the
**universe** set, which the device fetches from `fx serve` on demand, and the
product boots `workbench_session`. A NUC on its own has no package server, so
it needs:

1. **Every Camellia package in base** (in the image itself).
2. **Camellia as the boot session**, so nothing has to run
   `ffx session launch`.

Both come from one developer override, `//local:camellia_standalone`
(`//local/BUILD.gn`, blessed at `third_party_patches/local-BUILD.gn`):

```gn
assembly_developer_overrides("camellia_standalone") {
  product = {
    session = {
      url = "fuchsia-pkg://fuchsia.com/camellia_session#meta/camellia_session.cm"
    }
  }
  base_packages = [ ... every Camellia package target ... ]
}
```

Three facts shaped it:

- **This checkout's `fx set` has no `--with-base`.** It has `--with`
  (universe), `--with-test` and `--assembly-override`. Base packages for a
  Bazel-assembled product come from the override's `base_packages`.
- **`base_packages` takes package targets, not groups** -- assembly reads each
  one's `package_manifest.json`. So `//src/camellia` cannot be listed; the 22
  package targets are, and **a new Camellia package must be added to the list
  by hand**.
- **`--assembly-override` takes one override per assembly.** This one replaces
  `camellia_web_view` (the blocked Chromium experiment) rather than combining
  with it. The web view is left out of base for the same reason.

The operator adopted the override for FEMU too (2026-09-27): FEMU now boots
straight into Camellia, from base. `fx serve` plus `fx ota` still update the
packages over the network, so the development loop is unchanged.

## 2. The recipe

The NUC guide's `recovery-installer` workflow is marked broken
(`docs/development/hardware/intel_nuc.md`, "as of Jun 9, 2025"); the working
one is `src/firmware/gigaboot/boards/nuc/README.md`. The USB stick carries
**only the Generic Bootloader (GBL)**; the image is flashed from the
workstation over the network.

1. **Get GBL once:** `gbl_x86_64.efi` from the Android CI
   (`aosp_uefi-gbl-mainline` branch).
2. **Configure and build:**
   ```bash
   fx set workbench_eng.x64 --balanced \
     --with //src/camellia --with //src/camellia:tests \
     --with //src/firmware/gigaboot/cpp:gbl-installer \
     --assembly-override=//local:camellia_standalone \
     --args=gigaboot_gbl_efi_app='"/absolute/path/to/gbl_x86_64.efi"' \
     --args=rust_cap_lints='"warn"' --cargo-toml-gen
   fx build
   ```
3. **Check the image** (under `out/workbench_eng.x64-balanced/gen/build/bazel/
   output_base/execroot/_main/bazel-out/fuchsia_sdk_x64-opt/bin/products/
   workbench/assembly_eng.x64_product_assembly_out/`): `image_assembly.json`
   lists the Camellia packages under `base`, and
   `assembly_builder_forensics.json` carries
   `camellia_session#meta/camellia_session.cm`.
4. **Make the stick:**
   ```bash
   fx list-usb-disks
   fx mkinstaller --gbl /dev/sdX
   ```
5. **Flash.** In the NUC's BIOS enable EFI USB booting ("Boot USB Devices
   First"). Connect it by **Ethernet** (not a USB adapter), boot from the
   stick, and wait for it to appear as a Fastboot device in `ffx target list`.
   Then, with its IPv6 address:
   ```bash
   fx fastboot -s tcp:<ipv6%iface> getvar all                 # block-device:N entries
   fx fastboot -s tcp:<ipv6%iface> oem gbl-partition-info     # the USB stick holds gbl-installer.esp
   fx fastboot -s tcp:<ipv6%iface> flash gpt/<internal disk id> \
     src/firmware/gigaboot/boards/nuc/gpt.bin
   fx flash --no-bootloader-reboot
   ```
6. **Unplug the stick** once it boots into Fuchsia. It comes up in Camellia.
7. **Later builds:** `fx build`, then `fx serve` and `fx ota` against the NUC.

## 3. Verified so far

- **2026-09-27, assembly:** with the override, a full build assembles an image
  with **22 Camellia packages in base, none in cache**, and the session URL set
  to `camellia_session`.
- **2026-09-27, FEMU:** the operator booted FEMU on that image; it starts in
  Camellia with no `ffx session launch`.
- **Pending on the NUC:** the flash itself, 4K @ 60 Hz output, `ffx target` /
  Inspect / trace working over the network, and the H0a acceptance
  (`camellia_session` and two apps running on the NUC). Then H0's
  measurements: drag smoothness and D1 motion at real frame rates, and the
  held-key checks FEMU cannot make (B25, C6a's `Mod`+drag).
- **Pending on the NUC: the case's power button.** x64 Fuchsia has no ACPI
  power button driver (removed upstream in December 2023), so the button
  does nothing. Restoring one is H0a work (`ROADMAP_WM.md`, "Follow-ups,
  verified on the NUC"); until then a keyboard's power key is the button
  (F3b, `f3_power.md` §5.1).

A USB stick that *runs* Camellia, rather than only bootstrapping the flash,
is H0b: [h0b_live_usb.md](h0b_live_usb.md). It explains why the old
`recovery-installer` is not coming back, and why gigaboot without GBL cannot
replace step 1 (it flashes the disk it booted from, i.e. the stick).

## 4. Going back

To return a build to the served `workbench_session` setup, re-run the
README.md section 5's `fx set` without `--assembly-override`.
