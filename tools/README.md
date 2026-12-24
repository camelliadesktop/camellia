# tools

Host-side tools, each with its tests beside it (run by `run_all.py`'s
`host` stage). Python 3, standard library only.

| Tool | What |
|---|---|
| `gen_render_variants.py` | Generates `render/BUILD.gn`, the GPU builds of the app stack, from `//third_party/rust_crates/BUILD.gn`. Re-run after every `fx update-rustc-third-party`; `--check` exits 1 if it is stale. See [render/README.md](../render/README.md). |
| `new_app.py` | Makes a new application, and with `--applet` its panel applet, from [templates/](../templates/README.md), ready to build. |
| `format.py` | Formats Camellia's own sources in Fuchsia's style, with the tree's formatters ([STYLE.md](../STYLE.md)); `--check` is part of `run_all.py`'s host stage. Never touches the forks, vendored code or generated files. |
| `check_catalogues.py` | Checks Camellia's translation catalogues (syntax, ids and arguments against English, `BUILD.gn` lists) and reports coverage ([camellia_l10n](../camellia_l10n/README.md)). |
| `gen_zone_places.py` | Writes `camellia_settings/data/zone_places.tsv`, each time zone's city as latitude and longitude, from tzdata's `zone.tab`: what automatic light and dark computes the sun from (G9). |
| `aemu_host_layer/` | `run_femu_gpu_host.sh` runs the emulator on an Intel host's GPU, through a small Vulkan layer built beside it ([documentation/h0d_appliance_live_image.md](../documentation/h0d_appliance_live_image.md)). |
| `mklive.py` | Builds a bootable **live USB** image of Camellia for the Intel NUC: the whole system in RAM, the internal disk untouched. `--assemble` rebuilds and writes a stick or a raw image. See [documentation/h0b_live_usb.md](../documentation/h0b_live_usb.md). |

```bash
python3 src/camellia/tools/gen_render_variants.py --check
python3 src/camellia/tools/mklive.py --assemble -f -o out/camellia-live.usb.img   # an image file
sudo python3 src/camellia/tools/mklive.py --assemble /dev/sdX                     # a USB stick (whole disk)
```

`mklive.py` refuses to write to a device that is not a removable USB disk
(unless forced with `-f`), and `-f` is also what overwrites an existing
image file. Its tests (`test_mklive.py`) cover the image layout and those safety
checks.

The offline generators for third-party assets and data (icons, wallpapers,
keyboard layouts, colour ramps) are in
[third_party_patches/](../third_party_patches/README.md).
