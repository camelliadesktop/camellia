# BR6 — Camellia Browser: review fixes and a bundled home page

Status: **done** (2026-12-05; close-out §11). The fixes chosen from the review
(`br_backlog.md`; numbers are its rows).

## 1. A bundled home page (#1, #10)

The default home is `fuchsia-dir://camellia/index.html`, a page in the
browser's own package (`home/`, installed as `data/home/`), served to the
engine as a `CreateContextParams.content_directories` provider named
`camellia` (read-only; the engine can fetch its files, not list them). It
shows the Camellia logo (`camellia_icons/icons/camellia-logo.svg`) and
says, from the README: what the demo does, what it does not (#10), that
the engine is a frozen prebuilt without Safe Browsing (#1), what is kept
between runs, and the shortcuts. No script, no request to any site: a
fresh start sends nothing to the network.

`fuchsia-dir:` is typed as is in the address bar (it reaches only the
browser's own provider) and has no badge.

## 2. Keyboard

- **#2**: the Ctrl latch starts released each time the page takes the
  keyboard, and is updated only by what the page sees. Pure logic
  (`engine::CtrlLatch`), unit-tested.
- **#8**: the page is sent `CANCEL` for every key it holds when the
  keyboard leaves it (`engine::release_page_keys`), and the runtime
  releases the toolkit's held keys (B25's synthetic releases) on the
  first event after a key sink is installed.

## 3. The address bar

- **#3**: leaving the address bar without Enter drops the edit: the field
  shows the page's address again, and the badge returns. Two ways out: the
  field's `on_unfocus` (a click on the toolbar), and the page taking the
  keyboard (`set_page_keyboard(true)`): a click in the page goes straight
  to the page, so the field never sees it and never unfocuses.
- **#12**: what the bar shows for an `http(s)` URL drops `user:password@`
  (`address::display`), unit-tested.

## 4. The page under a notice (#4)

A notice is opaque, so the page under it must not take input: while one
is shown the page is covered (as under a menu, BR2) and the keyboard
goes back to the toolbar. Checked after every message
(`Browser::sync_covered`).

## 5. What the engine is handed (#5)

The context's service directory forwards only an allowlist
(`engine::ENGINE_PROTOCOLS`): exactly the protocols of WebEngine's shards
the manifest includes (base with syslog, audio, network, view, and for
the GPU build Vulkan with trace), plus the keyboard, which the app
serves. A unit test reads the shard files and holds the list to them.
`fuchsia.inspect.InspectSink` is not in the shards, so the engine
publishes no Inspect of its own through the browser.
No longer handed: `fuchsia.ui.pointerinjector.Registry`, the context
provider, fonts' experimental API, and anything a later `use` adds.

## 6. Privacy (#6)

Network pages are the user's: logs and Inspect carry only the scheme and
host (`address::redacted`), and Inspect's `browser/title` is empty for
them. A local page (`data:`, `about:`, `fuchsia-dir:`, this machine)
keeps its full URL and title in Inspect, which the scenarios read.

## 7. Clearing browsing data (#7)

The removal runs off the runtime's worker (`fuchsia_async::unblock`).
Its request (the marker) is removed only once the profile is gone; on
failure it stays (tried again next start), Inspect `browser/profile` is
`clear_failed`, and the browser menu says so under its item (a notice
would be cleared by the first page). The README says each build has its own
data.

## 8. The window's title (#11)

The header and the window manager's title are "page title — app name"
(`Demo: Camellia Browser`, or `(GPU)`), never the page's alone. The
same name is in the notices.

## 9. Documentation (#1, #10, #13, #14, #21)

README: the engine's update and Safe Browsing position, what the demo
cannot do, the data each build keeps, an engine crash. BR1 §4: the
executable-memory acceptance (#13). BR1 points at BR5 for the GPU; the
top-level README names the demo and its GPU build.

## 10. Tests (#22)

- Unit: the Ctrl latch, `display` without user-info, `redacted`, the
  engine allowlist against the shards.
- T3 `browser`: the home page is the bundled one; typed then abandoned
  text is dropped; a notice over the page holds its clicks; an `l` typed
  into a page after `Ctrl+L` arrives.
- T3 `browser_revoked_gpu` (default suite: no engine starts) and
  `browser_clear_data_gpu` (`gpu = true`).

## 11. Close-out (2026-12-05)

Measured on FEMU:

- The home page shows (logo, the three sections; title "Welcome —
  Demo: Camellia Browser"), from the package, with no network request.
- `https://example.com` loads with the padlock under the allowlist; the
  log says `the engine is handed 24 protocol(s)` and names what it
  withheld (`camellia.*`, `fuchsia.ui.pointerinjector.Registry`,
  `fuchsia.web.ContextProvider`, `fuchsia.fonts.experimental.Provider`,
  `fuchsia.inspect.InspectSink`); `BR1: loading https://example.com/…`.
- `browser` (92 steps): the bundled home page; an abandoned edit dropped
  (`address_chars` back to the page's); an `http://` refused with its
  notice, the page covered and its keyboard taken back, a click over the
  notice not reaching the page; `lollipop` typed into a page after
  `Ctrl+L`. Whether the old latch dropped `l` on FEMU was not reproduced
  (its timing depends on when the Ctrl release lands); the unit test
  states the case.
- `browser_revoked_gpu` (default suite) and `browser_clear_data_gpu`,
  `browser_gpu` (opt-in) pass.
- Not measured: #8's releases need a held key (the NUC); the failed-clear
  path needs a removal that fails (unit-level only).
