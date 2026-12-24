# camellia_test_puppet

A libcosmic application built **only for tests** (ROADMAP.md, Epic T, **T5** /
**B34**). It draws one line of text, captures no input,
and records everything it receives in its Inspect tree, so a test can assert
what a client **got** -- not only what the window manager did or what the
screen shows.

Design: [documentation/t4_t5_hermetic_e2e.md](../documentation/t4_t5_hermetic_e2e.md)
section 2.

## What it reports

Everything lives under `root/puppet`:

| Property | Type | Meaning |
|---|---|---|
| `keys_pressed_total`, `keys_released_total` | uint | iced `KeyPressed` / `KeyReleased` |
| `text` | string | the `text` of every key press, concatenated (last 256 bytes) |
| `key_log` | string | the last 64 key events as `+name` / `-name`, space separated (`+a -a +ArrowUp`) |
| `modifiers` | string | held modifiers from `ModifiersChanged`: a subset of `shift,ctrl,alt,logo` |
| `focused` | uint | 0/1, from `window::Event::Focused` / `Unfocused` |
| `focus_changes_total` | uint | |
| `pointer_x`, `pointer_y` | int | last `CursorMoved`, logical, window-local (-1 before any) |
| `presses_total`, `releases_total` | uint | mouse button events on the **main window** |
| `scale` | double | from `window::Event::Rescaled` |
| `width`, `height` | uint | from `Opened` / `Resized` |
| `commands_done_total` | uint | commands applied (T5a) |
| `popup_open` | uint | 0/1 |
| `popup_presses_total`, `popup_releases_total` | uint | button events on the popup surface |
| `popup_pointer_moves_total` | uint | pointer motion on the popup: it is placed and hittable |
| `transient_open`, `transient_focused` | uint | 0/1, the dialog window (S3.3) |
| `transient_presses_total`, `transient_keys_pressed_total` | uint | presses and keys on the dialog, kept apart from the main window's |

`key_log` names a character key as itself and a named key by its iced
`Named` variant. It exists for **absence** checks ("the puppet never saw
`+ArrowUp`"), which counters cannot make.

**A key held when the window loses focus is never reported as released.**
The runtime releases held keys on focus loss as winit *synthetic* events and
iced drops those, as upstream does on every platform. What the app does see
is `modifiers` going empty. Assert on `modifiers`, not on `key_log`, for
B25-style checks.

## Why Inspect, not `fuchsia.ui.test.input.*InputListener`

- The listener protocols carry neither focus nor window state.
- `ReportTextInput` has no sender identity, so two puppets reporting to one
  listener cannot be told apart. Inspect is per component by construction.
- Calling FIDL from iced needs the runtime's worker bridge on every event.
  An Inspect write is a VMO write from any thread.
- The tests already wait on the WM's Inspect facts (T2), so both sides of an
  assertion are read the same way.

## Using it

The puppet is a **subpackage** of `camellia_e2e_tests` and is not part of
the product or of any session. A test adds it to its realm by URL:

```text
camellia_test_puppet#meta/camellia_test_puppet.cm
```

It needs the capabilities of an ordinary libcosmic element: Flatland,
the composition allocator, sysmem, `fuchsia.ui.input3.Keyboard` and
`camellia.window.{WindowSelf, WindowGeometryRegistry}` (from the WM), and the
`icons` directory. It exposes `fuchsia.ui.app.ViewProvider`, which a test
uses to present it the way `element_manager` does (see
[../camellia_e2e_tests/README.md](../camellia_e2e_tests/README.md)).

Read its tree from a test with `diagnostics_reader::ArchiveReader` and the
selector `realm_builder\:<realm>/<child name>:root`.

## Commands (T5a)

The runtime owns the puppet's outgoing directory, so it cannot serve a
protocol. It is the **client** of `camellia.test.puppet.Controller`
(`fidl/camellia.test.puppet`, test-only) instead: it asks the test for its
next command with a hanging get, on the runtime's fasync worker, and applies
it the way a real application would.

| Command | Applied with |
|---|---|
| `set_title(s)` | `set_window_title` (C1b's path to `WindowSelf.SetTitle`) |
| `set_state(NORMAL\|MAXIMIZED\|MINIMIZED\|FULLSCREEN)` | `window::maximize` / `minimize` / `set_mode` (C6c's `RequestState`) |
| `open_popup {x, y, width, height, close_on_press}` | `winit_fuchsia_runtime::popup::get_popup`, anchored at `(x, y)` in the main window |
| `close_popup` | `destroy_popup` |
| `open_transient {width, height}` | `winit_fuchsia_runtime::set_next_transient_parent(Main)`, then `window::open` (S3.3) |
| `close_transient` | `window::close` |
| `hang(ms)` | blocks the interface's thread for that long: an app that has stopped responding (G4c) |
| `exit` | `std::process::exit(0)` with the window open: an app that quits on its own or crashes |
| `open_chooser {save, name}` | libcosmic's `cosmic::dialog::file_chooser` open (or save with `name` suggested), as an app asks (S3.5; S3.4 called `FileChooser` itself); its `/documents` (`tmp` storage) holds `hello.txt`. `root/chooser/answer`: the URL or the error; `root/chooser/contents`: what it read from the URL, after writing it for a save |

Results are never replies: the effect shows up in the puppet's tree and the
WM's, and a test waits on those. `close_on_press` destroys the popup on its
first press, the "dismissed mid-press" case whose release must not reach the
window under it (E5 section 3). The `Controller` use is optional, so a realm
that sends no commands may leave it unrouted.
