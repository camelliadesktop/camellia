# cosmic_multi_window_app

The **multi-window** fixture (ROADMAP_WM A8): upstream libcosmic's
`examples/multi-window`, unmodified in its application logic, plus the pieces
Camellia needs to exercise everything A8 built. Unmodified upstream code
running is the evidence that the multi-window port has no Camellia dialect.

What it exercises:

- **Additional toplevels.** "New Window" opens another Flatland view through
  `camellia.window` (`CreateToplevel`), placed by the window manager, with its
  own title, input and Inspect subtree (`root/windows/<koid>`, B30).
- **Close arbitration.** Closing the main window asks first ("Close this
  window?"), because the app opts out of `exit_on_close`; the window manager's
  close request and its deadline are both observable. Secondary windows close
  immediately.
- **The two kinds of menu**, side by side:
  - the **File / Help menu bar** in the header — libcosmic's standard
    `menu::bar`, an iced overlay inside the window, clipped by it;
  - **"Open popup menu"** — a Camellia **popup surface**: its own Flatland
    view, anchored under the button and free to leave the window.
- **About** in libcosmic's context drawer (Help → About).
- Text entry in every window.

## Popups: `get_popup` and `autosize`

The popup is opened with the libcosmic-shaped API
`winit_fuchsia_runtime::popup::get_popup` (E4 §15): a `window::Id` of the
app's own, a positioner in the window's logical coordinates, measured from the
button's real bounds (`container::visible_bounds`). Its view is wrapped in
`cosmic::widget::autosize` (E4 §14), so it is exactly as tall as its content:

- `MENU_WIDTH` (360) is fixed (`auto_width(false)`).
- `MENU_HEIGHT` (140) is only the size it **opens** at — a close guess so the
  fade-in rarely shows the correction. From the first redraw the popup
  measures itself and asks for its real height (`Popup.Reposition`); the log
  shows `A8: popup <koid> autosizes to WxH` once.
- The autosized axis must be `Shrink`: content that `Fill`s it would measure
  as the popup's maximum (`MENU_MAX_HEIGHT`, 1000).

This is the same pattern the panel's and the dock's menus use, and the one a
new application should copy.

## Run it

```sh
fx build //src/camellia //build/images/updates
ffx session add fuchsia-pkg://camelliadesktop.org/cosmic_multi_window_app_pkg#meta/cosmic_multi_window_app.cm
ffx log --filter cosmic_multi_window_app
ffx inspect show cosmic_multi_window_app   # one windows/<koid> subtree per window and popup
```

## What to look for

- "Open popup menu": the menu appears under the button, sized to its content,
  and a click outside or `Escape` dismisses it with a fade.
- "New Window" twice: each window is independent; closing a secondary one
  leaves the others; closing the main one asks, then quits the app.
- The File menu stays inside the window; the popup can extend past it.

## Manifest

The standard libcosmic client manifest (see `cosmic_hello_app`).
`camellia.window.WindowSelf` carries `CreateToplevel` and `CreatePopup` as well
as the per-window calls.

## Source

`src/main.rs` — the `Application` implementation, the two menus and `main`.
Design: `documentation/a8_multi_window_popups_applets.md` (§13 onwards).
