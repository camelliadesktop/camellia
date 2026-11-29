# camellia_clipboard

The clipboard, and the data of a drag between apps. A static child of the
session with no view, serving `camellia.clipboard.Clipboard` to every app,
the Files app, the file chooser, the shell and Settings (never the greeter).

## Policy

- **Only the focused view.** A call is allowed only from the view that has
  the keyboard, as the window manager reports through
  `camellia.window.FocusObserver`. Every call carries the caller's
  `ViewRef`, which proves which view it is.
- **Only an active session.** The clipboard is emptied whenever the session
  is not active (locked or logged out), learned from
  `camellia.accounts.SessionObserver`.
- **Fails closed.** While focus or the session state is unknown, everything
  is refused and nothing is held.
- **Payloads** are MIME-typed, each in a VMO: at most 16 types per item,
  16 MiB per item. A writer's VMO is checked before a byte is read (a
  pager-backed one could block every paste forever), read for exactly its
  declared size and copied into a VMO only the clipboard writes. Readers get
  it without write or resize rights.
- **Drag and drop across apps** uses the clipboard's drag slot: the source
  offers its data (`OfferDrag`), and only the one window the drop landed on,
  as the window manager names it, may read it (`ReadDrop`).
- **Nothing of a payload is logged** or published in Inspect: only counts,
  sizes and types.

Apps reach it through `window_clipboard`'s Fuchsia platform, which the app
runtime (`winit_fuchsia_runtime/src/clipboard.rs`) backs.

## Source

`store.rs` is the policy (pure, unit-tested); `vmo.rs` handles the payloads;
`main.rs` serves the protocol and watches focus and the session.

## Tests

- `fx test camellia_clipboard_tests`: the policy.
- `fx test camellia_clipboard_integration_tests`: the component.
- The golden scenarios `clipboard_lock`, `edit_clipboard` and
  `launcher_paste`, plus the drag-and-drop scenarios.

## Design

[documentation/b36_clipboard.md](../documentation/b36_clipboard.md);
drag and drop across apps:
[documentation/s6d_cross_app_dnd.md](../documentation/s6d_cross_app_dnd.md).
