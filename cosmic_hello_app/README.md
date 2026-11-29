# cosmic_hello_app

The smallest **libcosmic** application on Camellia: a counter with `+` and
`-` buttons (keys `Up`/`+`/`=` and `Down`/`-`), a 400x400 window, and a
libcosmic header bar. It is the "hello world" of the product path —
`winit_fuchsia_runtime::bootstrap()` then `cosmic::app::run`, with nothing
Camellia-specific in the application itself.

In the B8 golden screenshots it is the **client-decorated** window
(`floating_csd`, the front window of `focus_pair`, and one of the dock's
running apps in `dock`): libcosmic draws its own header, so the window manager
draws only the ring and the shadow.

## Run it

```sh
fx build //src/camellia //build/images/updates
ffx session add fuchsia-pkg://camelliadesktop.org/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm
ffx log --filter cosmic_hello_app
ffx inspect show cosmic_hello_app      # root/windows/<koid>/... (B30)
```

## What to look for

- Idle means **no presents**: `presents_total` stops moving a moment after
  the last input.
- Rapid `+`/`=` presses land on the final value with no nudge (B16a).
- Header-bar drag, resize from the edges, and the header's own minimize /
  maximize / close buttons all work (C6a, C6c).
- Minimize, wait more than a second and restore: the window parks, releases
  its buffers, and comes back painted (B12b).

## Manifest

`cosmic_hello_app.cml` is the standard libcosmic client manifest: Flatland and
its Allocator, sysmem, the keyboard, `camellia.window.WindowSelf` and
`WindowGeometryRegistry`, `camellia.settings.Theme`, `fuchsia.fonts.Provider`
(optional) and the `icons` directory. Copy it for a new application.

## Source

`src/main.rs` — the `Application` implementation and `main`.
