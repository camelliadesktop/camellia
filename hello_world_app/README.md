# hello_world_app

A counter written against **upstream iced 0.14** and run by
[`iced_fuchsia`](../iced_fuchsia/README.md): a title, the value, and `+`,
`-` and `reset` buttons. Keys: `+`/`=` increment, `-`/`_` decrement, `0` resets.

It is the iced-0.14 path's only application, and it is kept for two reasons:
it proves that path still works, and it is the **server-decorated** window in
the B8 golden screenshots (`floating_ssd`, and the back window of
`focus_pair`) — the window manager draws its title bar, controls, ring and
shadow, because this app declares nothing about decorations.

## Run it

```sh
fx build //src/camellia //build/images/updates
ffx session add fuchsia-pkg://camelliadesktop.org/hello_world_app_pkg#meta/hello_world_app.cm
ffx log --filter hello_world_app
```

## What to look for

- **Any width renders straight.** Resize through odd widths: edges stay
  vertical (B32; before it, every width that is not a multiple of 16 sheared).
- **The last click lands.** Click quickly and stop: the final value is shown
  without moving the mouse (B32).
- **Scale.** At a fractional `[scale] factor` the whole UI scales and pointer
  hits stay on target (G1 through `WindowSelf.WatchScale`).
- No `WatchFocused never accepted` warning in the log (B32: focus comes from
  the window manager).

## Manifest

`hello_world_app.cml` uses Flatland and its Allocator, sysmem, the keyboard,
`camellia.window.WindowSelf` (scale and focus, optional) and
`fuchsia.fonts.Provider` (optional). It uses no `icons` directory and no
settings — iced 0.14 has its own theme (`Theme::Dark` here).

## Limits

Everything `iced_fuchsia` does not do: no damage tracking (every frame is a
full repaint), no subscriptions, no popups, one window. See its README.

## Source

`src/main.rs` — the `Program` implementation and `main`.
