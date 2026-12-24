# camellia_bg

The wallpaper layer (ROADMAP G5): a small Rust component that shows one of the
bundled wallpapers behind every window. The window manager runs it as a
**shell surface** in the `background` band, anchored `fill` -- the whole
display, below every window and every other shell surface, reserving no space.

It is not a libcosmic application: it has no input, no fonts and no window
protocol, just a Flatland view with one image on it.

## What it shows

The `background` section of the configuration (`camellia.settings.Config`,
watched by hanging get, so a change in the Settings application is live):

- `wallpaper_dark` / `wallpaper_light` (G5b) -- one per mode: a name from the
  bundled set (`camellia_wallpapers`, `/wallpapers/index.ron`), or `""` for no
  image. With no image the window manager's solid desktop colour shows
  through, so the Desktop colour setting is the solid-colour case, not a
  second colour. **Which one shows follows the theme**: the layer also
  watches `camellia.settings.Theme` and reads `chrome.is_dark`, the same bit
  every libcosmic client restyles by, so toggling the mode switches the
  wallpaper with it. Nothing is drawn until the first theme snapshot (no dark
  flash in a light session); without the protocol it shows the dark choice.
- `scaling` -- `zoom` (fill the display and crop), `fit` (the whole image;
  the bars either side are the desktop colour, because the image is simply
  allocated at its fitted size), or `stretch` (ignore the aspect ratio).

Behind a panel along the top it draws a soft **shade** into the picture (C25,
`src/shade.rs`), so the panel needs no edge: in dark mode the light parts are
toned down, in light mode the dark parts are lifted. Its strength is
"Top bar shade" in Settings; Inspect has `shade_percent`.

## How it works

- A viewport resize or a configuration change rebuilds the picture. Decoding
  and scaling run on a worker `std::thread` with a generation counter, so a
  4K decode never stalls the hanging gets and a superseded decode is dropped.
- The loop then allocates one sysmem buffer at the placed size (honouring the
  negotiated stride), copies the rows in, registers the image and presents.
  The superseded image is released after that present.
- At rest it presents nothing, holds one mapped VMO and waits on two hanging
  gets.
- A bad or missing file is a warning and a blank layer; the compositor never
  decodes an image and never waits for this component. If the parent viewport
  or the Flatland session goes away it exits, and the window manager relaunches
  it with backoff.

## How it is launched

One entry in the configuration's `shell_surface` list
(`camellia_settings/data/defaults.ron`):

```
(
    url: "fuchsia-pkg://fuchsia.com/camellia_bg#meta/camellia_bg.cm",
    anchor: "fill",
    layer: "background",
    size: 0,
    exclusive_zone: 0,
    background: "",
    margin: 0,
),
```

It uses the `wallpapers` directory from `camellia_wallpapers` (a static
session child, K3) and, optionally, `camellia.settings.Config` and
`camellia.settings.Theme`; without the configuration it shows nothing.

## Inspect

`root/wallpaper`: `wallpaper`, `scaling`, `view` (the viewport size),
`decode_ms`, `resize_ms`, `upload_ms`, `rebuilds_total`, `presents_total`,
`failures_total`.

```sh
ffx inspect show camellia_bg
```

## Source

- `src/main.rs` -- the ViewProvider, the Flatland session, the event loop
  (layout, configuration, credits, decode results) and Inspect.
- `src/picture.rs` -- decode + scale on the worker; the sysmem buffer and
  Flatland image on the loop.

The index, the configuration slice and the placement arithmetic (`zoom` /
`fit` / `stretch`) are in the `camellia_wallpapers` library, which carries the
unit tests; this component has none of its own. Design:
`../documentation/g5_k3_wallpaper.md`.
