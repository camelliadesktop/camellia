# camellia_notifications_applet

The panel's notification applet (ROADMAP E5): a **bell** in the bar, the
**toasts** hanging under it, and the **history** popup. An ordinary libcosmic
application in its own component, built like `camellia_clock_applet`: the
panel launches it into its `applets` collection and embeds its view in a slot
of the bar.

It stores nothing. `camellia_notifications` (the daemon) is the single truth
for what exists, over `Notifications.WatchActive` and `WatchHistory`; this
process decides only how it is shown, and every button is a one-way verb on
the daemon whose effect comes back as the next snapshot.

## What it does

- **The bell** shows an unread badge (capped at `9+`, hidden under
  do-not-disturb). Pressing it opens or closes the history popup.
- **Toasts** are **sticky popups**, one per notification, stacked down from
  the bell's right edge, at most three on screen; the rest wait in the daemon
  and open as these thin out. Each card shows the app icon and name, the
  summary, a few lines of body and the action buttons.
  - Pressing the body invokes the `default` action; the other actions are
    buttons; the close button dismisses.
  - Hovering a card pauses its timer; it resumes on leave.
  - The applet sends `MarkShown` as each card opens, which is what starts the
    daemon's expiry timer.
- **The history popup** (360x480) lists closed notifications with relative
  times ("just now", "3 min ago") and lets you remove one or clear them all.
  Opening it marks the history read. It also holds the do-not-disturb toggle.

## Why toasts are popups

A popup is already a Flatland view of exactly the card's size that the window
manager places, shadows, injects into and fades. The only thing a menu lacked
was surviving clicks elsewhere, and that is `Positioner.sticky`: a sticky
popup survives an outside press, Escape and a workspace switch, and still goes
with its parent -- which here is a shell surface, so in practice it stays.
Only one popup can be opening at a time (a popup is claimed by the next
`window::open`), so toasts and the history popup open one after another.

## Source

- `src/main.rs` -- the application: the bell, the toast lifecycle, the history
  popup, the popup positioners.
- `src/stack.rs` -- which notifications are on screen, in which slot, and each
  card's height (pure). A card is opened at a computed height before its
  content is laid out, so `card.rs` is written to fit these constants.
- `src/card.rs` -- what one toast draws, styled like libcosmic's
  `applet::popup_container` at `radius_m`, which is the radius the window
  manager cuts the popup's shadow at.
- `src/history.rs` -- the history rows, relative times and the badge (pure).
- `src/client.rs` -- the FIDL bridge: the proxy lives on the runtime's fasync
  worker (`winit_fuchsia_runtime::shell::run_on_worker`), snapshots cross to
  iced through a `Subscription`.

Design: `../documentation/e5_notifications.md`.

## Trying it

Post notifications from the host with `notify-ctl`
(`camellia_notifications_ctl`); for example

```sh
... -c 'notify-ctl notify --summary "Build finished" --action default=Open --action later=Later'
```

## Tests

```sh
fx test camellia_notifications_applet_tests
```

On device, B8's `toast` golden captures a card.
