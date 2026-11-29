# cosmic_gallery_app

A single-window **libcosmic widget gallery** ("Camellia DE Gallery App",
1000x720): one scrolling column of the widgets a COSMIC application uses, so
that a runtime change can be checked against all of them at once. It was step
1 of [LIBCOSMIC_APPS_PLAN.md](../LIBCOSMIC_APPS_PLAN.md) and is the usual
application for hand QA of the client runtime.

What it exercises:

| Widget | Checks |
|---|---|
| Named icons | the `camellia_icons` package reaches libcosmic (`/icons`) |
| Latin + CJK + emoji text, two monospace faces | the K2 font stack (`fuchsia.fonts.Provider`) |
| `text_input` | keyboard focus, the A11/A12 key path, the B17 caret-blink damage |
| button, toggler, checkbox, slider, radio | pointer input and redraw |
| "Send test notification" | `camellia.notifications.Notifier` through `run_on_worker` (E5) |
| `dropdown` | libcosmic's menu **overlay** |
| `tooltip` | a hover overlay |

**Overlays, not popups.** `dropdown` and `tooltip` are iced overlays drawn
inside the gallery's own surface; libcosmic routes a dropdown to a separate
popup surface only on Wayland. So they need no window-manager support and are
clipped by the window, which is correct. For Camellia's popup *surfaces* see
`cosmic_multi_window_app`.

## Run it

```sh
fx build //src/camellia //build/images/updates
ffx session add fuchsia-pkg://camelliadesktop.org/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
ffx log --filter cosmic_gallery_app
ffx inspect show cosmic_gallery          # root/windows/<koid>/... (B30)
```

For a live view of the present pipeline while resizing or typing:

```sh
watch -n1 "ffx inspect show cosmic_gallery | grep -E 'presents_total|redraws_injected_total|acquire_waits_total|acquire_failures_total|liveness_violations'"
```

## What to look for

- Live resize (drag an edge): continuous repaint; `acquire_failures_total`
  stays near 0 while `acquire_waits_total` rises (B28).
- A focused text field blinks its caret at a caret-sized damage rect, not a
  full frame (B17).
- Minimize past a second and restore, switch workspaces away and back: the
  window returns painted (B12b, B29).

## Manifest

The standard libcosmic client manifest (see `cosmic_hello_app`), plus
`camellia.notifications.Notifier` for the notification button.

## Source

`src/main.rs` — the `Application` implementation and `main`.
