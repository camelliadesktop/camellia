# K4d — User-installed fonts

**Status: DONE — built, tested and QA'd on FEMU 2026-10-23.** §9 is the close-out. Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic
K, **K4d**. Builds on K4a (the server), K4b (lazy whole-collection clients)
and K4c (font choice). The spike's decision: [k4_font_architecture.md](k4_font_architecture.md)
§8.3.

## 1. Goals & Non-Goals

**Goals**

- A user can **install** a font file and **remove** one they installed. An
  installed font is a first-class member of the collection: listed by
  `ListTypefaces`, matched by `GetTypeface`, shown in the Settings Fonts page,
  choosable as the interface or monospace font.
- **No restart.** Every running client (the WM and every libcosmic
  application) learns of the change and can use the new family on its next
  frame.
- **The server validates before anyone parses.**
  - A file that does not parse as OpenType / TrueType / a collection is
    refused, as is one larger than 64 MiB.
  - So is a file whose family name equals a bundled family or alias
    (ignoring case and spaces). This stops a font from impersonating the UI
    face, and keeps "remove" from ever touching a bundled family.
- **Memory:** one VMO per installed file, held by the server like a bundled
  one; clients map it lazily (K4b).

**Non-goals**

- No file picker: that is Epic S. Until it exists, installation goes through
  `settings-ctl` (QA and operators), and the Settings page lists and removes
  installed fonts, with its Install button disabled and saying why, as theme
  import already does.
- No per-user scoping: one desktop, one store (`camellia_font_server`'s
  `/data`). It moves to the user volume with Epic S.
- No font download from the network.

## 2. Protocol: `camellia.fonts` (off-axis, privileged)

This is a system service, not compositing (SHELL_ARCHITECTURE §3i). Reading
fonts is already the two platform protocols, so the new library has only a
privileged half.

```fidl
library camellia.fonts;
type InstallError = flexible enum { INVALID = 1; SHADOWS_BUNDLED = 2; TOO_LARGE = 3; STORAGE = 4; };
type RemoveError  = flexible enum { NOT_FOUND = 1; };
type InstalledFont = struct { file_name string:128; families vector<string:128>:64; };
@discoverable closed protocol Manager {
    strict Install(resource struct { file_name string:128; file fuchsia.mem.Buffer; })
        -> (struct { families vector<string:128>:64; }) error InstallError;
    strict Remove(struct { file_name string:128; }) -> () error RemoveError;
    strict ListInstalled() -> (struct { fonts vector<InstalledFont>:256; });
};
```

- `file_name` is sanitised to a base name of `[A-Za-z0-9._-]` with a font
  extension. Installing an existing name replaces it.
- `Manager` is routed to the WM's `#privileged` (Settings) and to
  `camellia_settings_ctl`, and to nothing else.

## 3. Server

- **Storage.** `/data` (new `use storage: "data"`); installed files live in
  `/data/fonts/`. At start-up they are loaded after the bundled files, so
  bundled asset ids are stable and installed ones follow.
- **Install:**
  1. Size and name checks.
  2. Copy the buffer to `/data/fonts/<name>.tmp`.
  3. Open it and take its VMO, as for a bundled file.
  4. Parse with `font_file::parse`. No faces means `INVALID`; a family that
     folds to a bundled name means `SHADOWS_BUNDLED`. Either deletes the temp
     file.
  5. Rename into place.
  6. Rebuild the index from the kept records.
  7. Notify.
- **Remove** deletes the file, drops its asset, rebuilds and notifies.
  Clients that still hold the old VMO keep a valid mapping until they drop
  it, because handles keep it alive.
- **Index rebuild.** The server keeps every `FaceRecord`, whose coverage stays
  lazy and interned, and re-runs `Index::build`. Asset ids never change for
  surviving files, so a client's `asset_id` keys stay valid.
- **Notify.** For every registered `FontSetEventListener`, the server calls
  `OnFontSetUpdated` without blocking the Manager reply. Closed listeners are
  pruned. The platform server never implemented this (K4a §2).
- The server becomes mutable: its state moves behind a `RefCell` (one thread,
  as before).

## 4. Clients

- **`camellia_fonts::library`:**
  - `install` now returns which fontdb ids each asset produced (a
    `Registered` map).
  - `apply_update(db, &mut registered, new_library)` installs the faces of
    added assets and `remove_face`s those of removed ones.
  - `watch_font_set(callback)` serves a `FontSetEventListener` and registers
    it on `fuchsia.fonts.Provider`.
- **Runtime (`winit_fuchsia_runtime::fonts`).** On a change it fetches the
  library, takes the global font system, applies the update, and **bumps
  iced's `FontSystem` version**. That bump is what makes every cached
  paragraph re-shape (`paragraph.rs:220` compares versions). The runtime then
  re-sends the current theme through the existing theme subscription
  (`theme::poke`), which makes the application run `view()` again with no new
  API.
  - **Fork edit:** iced's `FontSystem` gains `pub fn bump_version(&mut self)`.
    Only `load_font`, which copies, bumps it today (K2 §8.4).
- **WM.** The listener sends `MessageInternal::FontSetChanged`. The WM fetches
  the library, applies it to `ChromeFonts`, and re-rasters titles
  (`on_style_changed` + `chrome_restyle_pending`).
- **Settings app.** Its own listener re-lists the families and the installed
  fonts. The Fonts page gains **Installed fonts**: each file with its
  families and a Remove button, plus a disabled Install button that names
  `settings-ctl`.

## 5. CLI

- `settings-ctl fonts list | install <path> | remove <file>`.
- `settings-ctl` gets its own `/data`, so a host file can be pushed there.
- `camellia_settings_ctl/install-font.sh <font file>` does push-then-install
  from the host in one step.

## 6. Performance

An install costs one file write, one parse, an index rebuild (~5 ms warm,
K4a) and one notification per client. Each client then lists (~11 round
trips), fetches handles for the new files and re-shapes once. Nothing runs
while the set is unchanged.

## 7. Security

- Font files are untrusted. The server parses first, in its own sandbox, with
  memory-safe parsers. A file that fails is never stored and never announced.
- Size cap: 64 MiB.
- A name sanitiser rules out path traversal.
- The no-shadowing rule blocks impersonation of bundled families.
- Clients receive `READ | MAP` handles only.
- Only `#privileged` and `settings-ctl` hold `Manager`.

## 8. Testing

- **Server unit tests:**
  - name sanitising (traversal, extension, characters);
  - the shadow check (case/space-insensitive, aliases);
  - asset-id stability across rebuilds.
- **Integration test** (with a vendored OFL test font that is not in the
  collection):
  1. `Install` returns the family, and `GetTypeface` finds it.
  2. A registered listener is notified.
  3. `ListInstalled` shows it.
  4. Installing a bundled family is refused; garbage is refused.
  5. `Remove` drops it.
  6. Restarting the server keeps an installed font.
- **`camellia_fonts` unit tests:** `apply_update` adds and removes exactly the
  changed assets' faces.
- **FEMU:**
  1. `install-font.sh Lobster-Regular.ttf`.
  2. The Settings Fonts page shows Lobster under Installed fonts and in the
     list, previewed in its own face, with no restart.
  3. Choosing it as the interface font restyles WM titles live.
  4. Remove it; it disappears from the page.
  5. `run_all.py` stays GREEN.

## 9. Close-out (2026-10-23)

**Shipped.**
- **`fidl/camellia.fonts`** (`Manager`: `Install`, `Remove`, `ListInstalled`).
- **`camellia_font_server`:** `store.rs` (the mutable `Collection`, name
  sanitiser, shadow check), `Manager` in `service.rs`, `/data/fonts` storage,
  and listener notification.
- **`camellia_fonts`:** `Registered`, `apply_update`, `resync`,
  `apply_change`, `watch_font_set`, `refetch_library`.
- **Clients:** the runtime follows changes (`fonts::follow_font_set` +
  `theme::poke`), the WM follows them (`MessageInternal::FontSetChanged`,
  `ChromeFonts::refresh_library`), and the Settings app has an Installed
  fonts section that refreshes itself.
- **CLI:** `settings-ctl fonts list|install|remove` plus
  `install-font.sh`.
- **Fork edit:** `FontSystem::bump_version` in iced, blessed, patch
  regenerated, round-trip verified.
- **Routing:** `Manager` to `#privileged` and `settings-ctl` only; `data`
  storage to the server and `settings-ctl`.

**Tests.**
- New unit tests: name sanitising, the shadow check, `apply_update`,
  `resync`.
- Two new integration cases against the real server (8 in all):
  - install, then served, listed and announced, then removed;
  - garbage, a bad name and a bundled family are refused, and nothing
    refused is stored.
- `run_all.py` GREEN: 28/28 packages, 26/26 golden scenarios.

**On FEMU (Lobster):**
1. `install-font.sh` installed it. All seven clients (WM, panel, dock,
   launcher, two applets, Settings) applied **+1 face within 3 ms**, and the
   Settings page showed it under Installed fonts with no restart.
2. `settings-ctl theme fonts interface Lobster` then switched the panel and
   the Settings app's text to Lobster live. That is a family that did not
   exist when those processes started.
3. Restarting the font server kept the font (`104 files (1 installed)`).
4. Settings' **Remove** button removed it: every client applied −1, and the
   page refreshed.

**One defect the QA found, fixed before close-out.** Restarting the font
server left every client subscribed to the dead instance, so they would
silently miss every later change. A restarted server can also reuse an
asset id for a different file, which a diff would mistake for "unchanged".
- `watch_font_set` now re-registers with the successor (once a second while
  it is absent).
- It reports `FontSetChange::Reconnected`, and clients answer that with a
  full `resync`, never a diff.
- Measured: all seven clients resynchronised (+170 −170 faces) within about
  2 s of the restart.

**Known and accepted.**
- **Bold text stays in a fallback face.** Lobster ships one weight, and
  text asking for bold (libcosmic section headings and header titles) falls
  back to another face, because the stack synthesises no bold (K2's
  lesson). A single-weight family is a poor interface font, and that is the
  user's choice to make.
- **No file picker yet:** `install-font.sh` is the install path until Epic S.
