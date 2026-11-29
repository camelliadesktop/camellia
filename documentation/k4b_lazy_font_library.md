# K4b — `camellia_fonts` v2: every client sees the whole collection, lazily

**Status: DONE — built, tested and QA'd on FEMU 2026-10-23.** §7 is the close-out. Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic
K, **K4b**. Built on [k4a_camellia_font_server.md](k4a_camellia_font_server.md);
the measurements behind it are in [k4_font_architecture.md](k4_font_architecture.md)
(cited as K4 §n).

## 1. Goals & Non-Goals

**Goals**

- The WM (`ChromeFonts`), `winit_fuchsia_runtime` and `iced_fuchsia` register
  **every face the font server lists**, all 169 of them, instead of K2's fixed
  five-entry `FontPlan`. An app can then name any installed family, and
  cosmic-text's fallback reaches every script with no tofu.
- **No duplicated memory objects:**
  - each process holds one *handle* per file, a duplicate of the server's
    single VMO;
  - each file is *mapped* only when cosmic-text first reads it;
  - no font bytes are ever copied.
- **No IPC on a render thread.** All FIDL happens at bootstrap, on the
  runtime's fasync worker, before the first layout. That is the existing K2
  ordering contract.
- **The same install code in all three places**, `camellia_fonts::install`,
  so SSD and CSD text cannot diverge (C2 §11).
- **Graceful degradation:**
  - if `fuchsia.fonts.experimental.Provider` is not routed, fall back to K2's
    `FontPlan` through `fuchsia.fonts.Provider`, unchanged;
  - if neither is routed, keep today's floors (the WM's packaged Roboto,
    libcosmic's embedded faces).

**Non-goals**

- No font choice: the WM still points `SansSerif` at Roboto. That is K4c.
- No change notifications (K4d).
- libcosmic's embedded Open Sans stays (K4e).
- No cosmic-text fork.

## 2. Design

```
bootstrap (async, fasync worker)
  experimental.ListTypefaces(all)    ~11 pages        -> Vec<ListedFace>  (pure conversion)
  GetTypefaceById(asset) x files     pipelined         -> one VMO handle per file
  install(db, &library):  per face   fontdb::push_face_info(FaceInfo{
        families: [listed family] + cosmic-text alias names,
        post_script_name: synthesised ("NotoColorEmoji-..." keeps cosmic-text's
                          `contains("Emoji")` test true, system.rs:36),
        style / weight / stretch from Style2, monospaced = generic MONOSPACE,
        source: Source::Binary(Arc<LazyFont>) shared by every face of a file })
render thread
  LazyFont::as_ref() -> OnceLock: vmar_map(handle) on first read, no IPC
```

- **Handles are eager, mappings are lazy.** A synchronous `GetTypefaceById`
  inside `as_ref()` would have been the purest form of lazy, but cosmic-text
  defeats it. `get_font_matches` builds a `FontMatchKey` for **every face in
  the database**, and reads face data for each one whose weight differs from
  the request, to check for a `wght` axis (`cosmic-text-0.19.0/src/font/system.rs:36-43`,
  `:359-376`). So the first shape of any `Attrs` touches nearly every file
  (K4 §4.2 measured 43 of 77). Doing ~100 round trips on the render thread is
  not acceptable. Fetching the handles up front is ~100 pipelined replies on
  the worker. A handle is a reference to the server's one VMO, so it
  duplicates no memory object.
- **What that touch costs once mapped:** a header page per file, the blob's
  shared, already-resident pages. That is address space, not memory. The
  `files_mapped` Inspect counter makes it visible instead of hiding it.
- **Aliases live in the client.** cosmic-text's unix fallback list asks for
  "Noto Sans Arabic", "Noto Sans Thai" and so on (K4 §5), while the files say
  "Noto Naskh Arabic UI" and "Noto Sans Thai UI". Those names are a property
  of *this client's shaping engine*, not of the collection: another engine
  would ask for other names. So `camellia_fonts` carries the map from served
  family to cosmic-text's name, and adds the second name to the `FaceInfo`.
  The server's catalog aliases still serve `GetTypeface` by name.
- **Inspect.** `root/fonts` in the WM and in every `winit_fuchsia_runtime`
  app holds `source` (`library` / `plan` / `none`), `files`, `faces` and
  `files_mapped` (live).

## 3. API & Protocol

There is no new FIDL. Clients newly `use` `fuchsia.fonts.experimental.Provider`
(optional) beside `fuchsia.fonts.Provider`:

- the session already offers it to `#camellia_wm` and `#elements` (K4a);
- the WM now `use`s it and offers it onward to `#shell`, `#privileged` and
  `#applets`;
- every client manifest that uses `fuchsia.fonts.Provider` gains the second
  `use`.

## 4. Performance

- **Bootstrap:** about 11 `GetNext` calls plus about 103 pipelined
  `GetTypefaceById` calls, then 169 `push_face_info` (K4 §4.2: 70 µs for 143).
  K2's plan was 5 round trips and 5 maps. Budget: **< 30 ms warm** added to
  launch on FEMU, logged.
- **Memory:** zero private font bytes, as before. Handles are about 103 per
  process. The mappings come into existence lazily.
- **First shaping:** about 100 `vmar_map` calls on first contact with an
  `Attrs` (header pages only), then cached by cosmic-text.

## 5. Security

- Handles carry `READ | MAP` only (K4a).
- The extra protocol is read-only metadata from Camellia's own server.

## 6. Testing

- **`camellia_fonts` unit tests:** listing conversion (`TypefaceInfo` to
  `ListedFace`, PostScript-name synthesis, aliases); `LazyFont` maps once and
  counts; paging stops at the empty page.
- **Integration** (in `camellia_font_server_integration_tests`, which has the
  real server): the production client path end to end. That is
  `connect_library` over the served protocols, `install` into a fresh
  `fontdb`, then a cosmic-text `FontSystem` shaping all 25 K4 scripts with
  cosmic-text's own fallback. Pass criteria: **zero notdef glyphs**, and
  `files_mapped < files`.
- **FEMU:**
  - `root/fonts` shows `source = library` in the WM and an app;
  - an app logs the whole collection;
  - B8 stays green, which shows no visible change for Latin titles;
  - the gallery renders the scripts K2 left as tofu.

## 7. Close-out (2026-10-23)

**Shipped.**
- `camellia_fonts::library`, containing `ListedFace`, `LazyFont`, `Library`,
  `fetch_library` / `connect_library`, `install` and `record_inspect`.
- All three seams switched over: `ChromeFonts::load` / `from_library`, and
  `load_system_fonts` in both runtimes. Each falls back to K2's plan.
- `fuchsia.fonts.experimental.Provider` is now `use`d by the WM and by all 11
  client manifests, and offered onward by the WM to its collections and by
  the panel to its applets.

**Tests.**
- 7 new `camellia_fonts` unit tests.
- A sixth font-server integration case,
  `the_client_library_shapes_every_script`. It runs the production client path
  against the real server: list, handles, `install`, then cosmic-text with its
  own fallback. All **25 scripts shape with zero notdef**, and Kana and Hangul
  now resolve to the JP and KR faces. This is the K4b acceptance for **SSD and
  CSD text both**: the WM and the runtimes install through this function into
  this cosmic-text, and an SSD title and a CSD header differ only in the
  `Attrs` they shape with.
- `run_all.py`: build PASS; unit 28/28. The golden stage failed once, on
  `dock_click`: `cosmic_hello_app` never launched after the dock press, and
  that is input, not fonts. It then passed 3/3 alone, and the whole golden
  stage passed 26/26 on the re-run. Recorded as an intermittent flake. **No
  golden pixel moved**, so Latin titles render exactly as under K4a.

**Measured on FEMU.**

| What | Value |
|---|---|
| Library fetch in the WM, cold at boot | 17 ms (169 faces, 103 files) |
| Library fetch in each shell client and applet | 2-7 ms |
| Library fetch in an app launched later | 0-4 ms |
| Files mapped in the WM, before any SSD window | **0** of 103 |
| Files mapped in the panel, after drawing | 54 |
| Files mapped in the test, after a first Latin shape | 55 |
| Files mapped in the test, after all 25 scripts | 77 |

The budget was < 30 ms.

**The finding worth keeping.** Lazy *registration* is free (0 files mapped
until something draws), but cosmic-text's first match of an `Attrs` reads
every face whose weight differs from the request, to look for a `wght` axis,
so the first text maps about half the collection. Each such map is one
`vmar_map` of an already-resident shared blob, read for a header page: address
space, not memory. Fetching the handles eagerly at bootstrap is what keeps
that off the render thread's IPC. Getting it down to "only what is drawn"
would mean teaching cosmic-text that a face is not variable, a vendored-crate
change that is deliberately not made here.
