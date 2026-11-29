# camellia_file_chooser — the system file chooser

**Licence: GPL-3.0-only.** This package links the cosmic-files fork
(`third_party_patches/forks/cosmic_files`, GPL-3.0), so the binary and package
are GPL-3.0. It is an isolated component: apps talk to it over
`camellia.files.FileChooser` (FIDL, BSD) and keep their own licence
(SHELL_ARCHITECTURE.md §7d, `documentation/s3_file_chooser.md` §5).
Distributing a binary of it means offering this source and the fork's.

## What it is

COSMIC's own file dialog (cosmic-files' dialog mode), drawn for any app.
An app hands over the folders it can already reach (its own folder
read/write, the media folders read-only) and gets back paths inside them;
the picker has no access of its own to the user's files, and of the app that
asked it knows only its name (`s3_file_chooser.md` §2-4, §4.13).

- **Where:** a static child of the user layer (`camellia_user_session`),
  started by the first `FileChooser` connection, gone at logout.
- **Windowless:** `winit_fuchsia_runtime::bootstrap_windowless()` and
  libcosmic's `no_main_window`; each request opens one dialog, a transient
  (`WindowSelf.CreateTransient`) of the asking window, modal to it.
- **Per request** (`src/service.rs`, on the runtime's FIDL worker): check
  it (`src/request.rs`: place ids, `Save` needs a writable place, one
  dialog per window or `BUSY`), bind each place at `/request/<n>/<id>`, ask
  the window manager for the dialog's window (a bad parent is `INVALID`, not
  a crash), hand it to the app, await the answer, unbind, reply.
- **The dialog** (`src/picker.rs`): one cosmic-files `Dialog` per request,
  its messages tagged with the request. The fork confines each dialog to its
  own places (`fuchsia::within`, `Tab::roots`): sidebar, path bar, going up,
  typed paths and history all stay inside them.
- **The app's folder** is labelled with the app's name, the one thing the
  picker learns about the app: `CreateTransient` answers the parent app's
  launch name (S3.5).
- **Size:** 720x480 logical (the WM scales it), details pane closed; the
  picker forwards each dialog window's focus to its dialog (`set_focused`),
  since only the focused dialog's subscription runs.
- **State:** cosmic-files' dialog settings go to the picker's `/tmp`.

## Inspect

`root/file_chooser`: `requests_total`, `open_dialogs` (requests holding a
window), `shown_dialogs` (dialog windows up), and `picked_total`,
`cancelled_total`, `busy_total`, `invalid_total`, `failed_total`.

```
ffx inspect show core/session-manager/session\:session/user\:session/camellia_file_chooser
```

## Tests

- Unit: `fx test camellia_file_chooser_tests` (`src/request.rs`); the fork's
  confinement has its own tests in `fuchsia.rs`.
- T4: `camellia_e2e_tests`, the `*chooser*`, replace and stop-the-picker
  cases: the test puppet asks through libcosmic's API (`open_chooser`).
- T3: `open_dialog_example`, `open_dialog_example_read`: libcosmic's
  unmodified open-dialog example (`//src/camellia/cosmic_open_dialog`).
