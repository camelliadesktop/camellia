# K4 — Spike: the font architecture, and how an app sees every installed font

**Status: DONE (spike) — 2026-10-23.** Source audit plus FEMU measurements
from a hermetic probe (`testing/k4_font_probe`). Every claim cites source
(`path:line`) or a probe line (`K4|...`). The recommendation in §8 becomes
the build plan for **K4a-K4e**, K5 and K6 (§9).

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic K, **K4**. Background:
[k2_font_provider_stack.md](k2_font_provider_stack.md),
[k2b_wm_chrome_font.md](k2b_wm_chrome_font.md).

## 1. Decisions taken (operator, 2026-10-23)

1. **Camellia serves its own fonts** with a Camellia font server, a static
   session child. It speaks the platform's **existing** FIDLs
   (`fuchsia.fonts.Provider` and `fuchsia.fonts.experimental.Provider`) over
   a Camellia collection plus user-installed fonts. Two alternatives were
   rejected. Patching the platform's routing (`core.cml`,
   `session_manager.cml`) can never serve user fonts. A session-local
   instance of the stock `font-server` has the same limitation, one level
   down.
2. **Baseline coverage is every script group:** Latin, Greek, Cyrillic, CJK,
   Arabic and Hebrew (RTL), Indic, and Thai plus SE Asian.
3. **Fonts are installed through a privileged FIDL,** `camellia.fonts.Manager`.
   It is routed to the Settings application only. The server validates every
   file before any app parses it.
4. **The collection holds everything**: every platform family plus
   Camellia's additions. A **starred** set (the UI family and common faces)
   is listed first, everything else after it. Every libcosmic client can use
   every font.
5. **K6's UI face is chosen in K5** from a measured shortlist (§7).
6. **Measurements come from a hermetic probe**, not from the session.

## 2. The stack today (source-verified)

```
prebuilt/third_party/fonts (CIPD, 326 MB, 92 files)
  -> //src/fonts/collections:open-fonts-collection          (font_collection GN template)
  -> asset-provider pkg -> core/font_provider (stock font-server)  [via workbench.patch]
       fuchsia.fonts.Provider ............ routed core -> session-manager -> session
       fuchsia.fonts.experimental.Provider exposed by core/font_provider, NOT routed
  -> camellia_fonts::FontPlan: 5 GetTypeface calls (by name / code-point probe)
  -> fontdb::Database (load_font_source: parses every face's name table)
  -> cosmic-text 0.19 (matching, fallback, shaping) -> swash (raster) -> tiny-skia
       used by camellia_wm (ChromeFonts), winit_fuchsia_runtime, iced_fuchsia
  + inside every app binary: libcosmic EMBEDDED_FONTS (Open Sans x5, Noto Sans Mono x2,
    ~2.1 MB, libcosmic src/app/mod.rs:891) and iced's Fira Sans + Iced-Icons
    (libcosmic iced/graphics/src/text.rs:136)
```

Facts that shape the design:

- **Choosing the collection.** The product picks it with
  `platform.fonts.font_collection`
  (`src/lib/assembly/platform_configuration/src/subsystems/fonts.rs:19-44`).
  Camellia already sets that through `third_party_patches/workbench.patch`.
- **The stock server is frozen at start-up.** It builds its collection once,
  from manifests (`src/fonts/src/main.rs:66-81`). Its manifest has no
  variation axes: each style is its own typeface entry
  (`src/fonts/manifest/src/v2.rs`).
- **It hands out fresh VMOs for large files.** Its asset cache is bounded by
  the manifest's `cache_size_bytes`, 8 MB in this collection, so the 19.5 MB
  CJK and 9.9 MB emoji files are re-opened as a **new VMO** on every request
  (`src/fonts/src/font_service/asset/collection.rs:187-230`, `loader.rs:92`).
- **It does not implement change events.**
  `RegisterFontSetEventListener` is `unimplemented!()`
  (`src/fonts/src/font_service/mod.rs:495`). The stable FIDL has it
  (`sdk/fidl/fuchsia.fonts/font_provider.fidl`, `events.fidl`), so a
  Camellia server can implement it.
- **What the experimental API offers.** `experimental.Provider`
  (`sdk/fidl/fuchsia.fonts.experimental/provider.test.fidl`,
  `@available(added=HEAD)`) has `ListTypefaces` (16 results per page),
  `GetTypefaceById` and `GetTypefacesByFamily`. `TypefaceInfo` carries the
  asset id, font index, family, `Style2`, languages and generic family, but
  **no PostScript name and no coverage**. In-tree Rust builds at HEAD, so
  Camellia can implement and consume it.
- **How the font choice works today.** It lives in libcosmic's `CosmicTk`
  (`interface_font`, `monospace_font`; libcosmic `src/config/mod.rs:77-160`),
  which defaults to "Open Sans" / "Noto Sans Mono". On Linux a cosmic-config
  watch updates it (`src/app/cosmic.rs:629`, `:1483`). On Fuchsia that watch
  is dead, exactly as the theme watch was before G3's
  `cosmic::theme::fuchsia` source.
- **The WM's families are hard-coded.** It names Roboto / Roboto Mono /
  Roboto Slab directly (`camellia_wm/src/chrome_fonts.rs:181-183`).

## 3. Q1 — the collection (probe `q1`, FEMU)

The probe reads `K4|q1|files=77|bytes=330334436|faces=143|families=43`. The
`.ttc` files contribute several faces each. The stock manifest counts 136
typefaces in 41 families because it groups some names differently
(`out/default/obj/src/fonts/collections/open-fonts-collection_all.hermetic_assets.font_manifest.json`).

**Script gaps.** Nothing in the prebuilt tree covers **Lao, Khmer, Myanmar
or Sinhala** (`prebuilt/third_party/fonts/notosans*`). Even with the whole
collection loaded they shape to all-notdef (§5). The tree also has **no Latin
Noto Sans**: Roboto supplies Latin, Greek and Cyrillic.

**Not in the collection but in the tree.** Arimo, Tinos, Cousine (metric
clones of Arial, Times and Courier), NanumGothic, MTLc3m and
`NotoColorEmoji.v121.ttf`. "Everything" (decision 4) can take them too.

## 4. Q3 — VMOs, registration, laziness (probes `q3_*`, FEMU)

### 4.1 How a blob becomes a VMO

Measured on `NotoSansCJK-Regular.ttc`:

| Request | Result |
|---|---|
| `GetBackingMemory(READ)`, called twice | A new child VMO each time, with **distinct** koids *and* distinct parent koids. `PAGER_BACKED`, `committed=0`. |
| `READ\|PRIVATE_CLONE` | Same as `READ`. |
| `READ\|SHARED_BUFFER` | `NOT_SUPPORTED` on blobs. |
| `fdio_get_vmo_copy` (what the stock server uses), then read every page through a mapping | Still `committed=0 populated=0` on the child. The pages belong to the blob's pager VMO and are **shared system-wide**. |

**Conclusion.** Physical font memory is *already* never duplicated across
processes. The duplication that remains is in three places:

- **Kernel objects:** one VMO per open, per request.
- **Per-binary embedded fonts:** about 2.1 MB in libcosmic plus iced's, in
  every app blob.
- **Per-process mappings** of files a process never draws.

"One memory object per font file" therefore means the server opens each
file **once**, holds that VMO for its lifetime, and returns
`duplicate_handle(BASIC | READ | MAP)` to every client. That is what the
stock server's cache does, but only for small files (`asset/asset.rs:30-37`).

### 4.2 Registration cost

Serial runs, cold after a reboot (uptime 18 s) and warm. The numbers agree.

| Path | FEMU cost |
|---|---|
| Eager: map 77 files and `load_font_source` all 143 faces | `map_us≈4700`, **`parse_us≈470`**; pages populated: 127 KB total |
| Lazy: `fontdb::push_face_info` x143 (`fontdb-0.23.0/src/lib.rs:587`, "doesn't parse") | **`push_face_info_us≈70`**, 0 files mapped |
| `FontSystem::new_with_locale_and_db` on the lazy database | `font_system_us≈3`, 0 files mapped |
| First shape of a Latin paragraph, lazy | `≈2600 µs`; maps **43** files |
| First code point no font covers | **`≈10500 µs`**; maps 34 files |
| Second uncovered code point | `≈840 µs` |

The first, parallel run reported 88 ms parse and a 458 ms miss. That was four
cases contending for FEMU's CPUs, and it is excluded.

**Why 43 files on the first shape.** `FontMatchKey::new` reads face data for
every face whose weight differs from the request, to check for a `wght` axis
(`cosmic-text-0.19.0/src/font/system.rs:36-43`). It touches header pages
only. The result is cached per `Attrs`.

**Why the miss costs 10 ms.** cosmic-text's last-resort stage builds a `Font`
for every candidate face (`font/fallback/mod.rs`, `other_i`). That happens
once per process; the second miss reuses the cache.

**Correction to K2 §4a and to K4's own premise.** Per-face registration is
**not** the obstacle: eager registration of the whole collection costs about
5 ms on FEMU. Lazy registration is still the right design, for two
different reasons:

- It costs O(1) IPC, instead of one VMO handle per file per process.
- It maps nothing a process never draws.

FEMU's storage is cached by the host, so the **NUC cold-SSD numbers are
still owed** (K4a acceptance, H0).

### 4.3 Laziness needs no fork edit

The probe's `LazyFile` is a `fontdb::Source::Binary(Arc<dyn AsRef<[u8]>>)`
whose `as_ref()` maps the file on first use. fontdb and cosmic-text accept
it unchanged, and `monospace_fallback` is off in our build, so construction
reads nothing. One constraint: cosmic-text detects emoji with
`post_script_name.contains("Emoji")` (`system.rs:36`). An index built from
`TypefaceInfo`, which has no PostScript name, must synthesise one.

## 5. Script coverage (probe `q_script_coverage`, FEMU)

The sample is one word per script, 25 scripts in total.

| Setup | Result |
|---|---|
| **Today: K2's `FontPlan::v1()`** (Roboto R/B, Roboto Mono, CJK, emoji) | **Tofu** for Armenian, Georgian, Hebrew, Arabic, Devanagari, Bengali, Gujarati, Tamil, Telugu, Kannada, Malayalam, Sinhala, Thai, Lao, Khmer, Myanmar and Ethiopic, plus 1 of 3 symbols. Latin, Greek, Cyrillic, CJK and emoji are fine. libcosmic's embedded Open Sans covers none of the tofu scripts. |
| The whole collection, names as shipped | Everything except **Lao, Khmer, Myanmar and Sinhala**. Arabic and the Indic scripts arrive only through the **last-resort stage** (~1 ms each, mapping up to 10 unrelated files), because cosmic-text's unix list asks for "Noto Sans Arabic", "Noto Sans Thai", "Noto Sans Devanagari" and so on (`font/fallback/unix.rs:72-120`), while Fuchsia ships "Noto Naskh Arabic UI", "Noto Sans Thai UI", ... |
| The whole collection plus **7 family aliases** | Same coverage, each script resolved **directly** (0.1-0.2 ms, mapping only its own file). |

So the fallback names are fixed in **data**: the server's index carries
aliases. That needs no cosmic-text fork.

## 6. Answers to the six questions

1. **The collection:** §3.
2. **Routing `experimental.Provider`** from the platform would need
   `core.cml` (or a core shard) plus `session_manager.cml`'s offer to
   `#session`. That is moot under decision 1: the Camellia server is a
   session child, so every route lives in `camellia_session.cml`.
3. **Lazy registration:** yes, with no fork edit (§4.3), and cheap (§4.2).
4. **How Camellia adds fonts:** into its own font server's package. There
   are no font manifests and no product change; §8.2.
5. **User-installed fonts:** `camellia.fonts.Manager.Install`. The file lands
   in the server's own storage (moving to the user volume with Epic S), and
   clients are notified with the stable
   `FontSetEventListener.OnFontSetUpdated`; §8.3.
6. **The picker, and how a choice reaches apps:** §8.5.

## 7. K6 shortlist (for K5 to measure)

Every candidate is SIL OFL 1.1.

| Family | Coverage | Notes |
|---|---|---|
| **Inter** (rsms/inter 4.x) | Latin, Greek, Cyrillic | Closest open design to SF; drawn for unhinted screens. Variable roman + italic with `wght` and `opsz` axes. **"Inter" is a Reserved Font Name**, so a subset or modified file may not be called Inter. Ship upstream binaries unmodified. Other scripts fall back to Noto. |
| **IBM Plex Sans** | Latin, Greek, Cyrillic; separate Plex Sans Arabic, Hebrew, Thai, Devanagari, KR and JP families | The most coherent multi-script identity under one design. A variable weight build exists; which scripts it covers must be checked against the release files. Less macOS-like. |
| **Noto Sans** | Every script, as separate Noto families | Neutral, and the safest coverage. Reads Android/Linux. Fills the tree's missing Latin Noto Sans. |

Mono pairings to measure: JetBrains Mono, IBM Plex Mono and Noto Sans Mono.
Emoji stays **Noto Color Emoji**, already verified rendering in colour (K2).

Variable fonts need nothing from the server. cosmic-text applies `wght` per
weight request (`Font::new(db, id, weight)`, `font/mod.rs:122`;
`variable_weight_match`, `system.rs:38`). The index registers a variable
file as one face.

## 8. Recommendation: the Camellia font server

### 8.1 Topology

```
camellia_font_server (static, eager session child; package camellia_font_server)
  /pkg/data/fonts/*             build-time collection (platform bundles + Camellia additions)
  /pkg/data/catalog.ron         hand-written hints: aliases, starred, generic family,
                                fallback chain, per-file overrides
  /data/fonts/*                 user-installed fonts (Epic S: the user volume)
  at start-up: open every file ONCE, keep its VMO, parse it into an in-memory index
               (measured ~5 ms for the whole collection, §4.2)
  serves:
    fuchsia.fonts.Provider                -> #elements, #shell, #privileged, #applets, WM
    fuchsia.fonts.experimental.Provider   -> same set
    camellia.fonts.Manager (privileged)   -> #privileged only (Settings)

clients (WM, winit_fuchsia_runtime, iced_fuchsia) via camellia_fonts v2:
  ListTypefaces(all) -> push_face_info xN with LazyVmo sources (0 VMOs)
  first as_ref() of a face -> GetTypefaceById(asset_id) (sync) -> map read-only
```

The platform's `core/font_provider` stays as it is, for Chromium and any
non-Camellia client. Identical files are identical blobs, so Camellia's
package stores no second copy (blobfs is content-addressed).

### 8.2 The collection (decision 4)

- **Platform files:** depend on the existing `local_font_bundle` targets
  (`//src/fonts/collections:*-local`, as the probe does), plus the in-tree
  extras from §3. Install them under `data/fonts`.
- **Camellia additions,** vendored OFL files under
  `camellia_font_server/fonts/`, with LICENSE and NOTICE entries:
  - Noto Sans Lao, Khmer, Myanmar and Sinhala (the §3 gaps);
  - Latin Noto Sans;
  - the K6 family and its mono.
- **`catalog.ron`** is the only hand-maintained data. It holds:
  - the **aliases** (§5);
  - the **starred** families, in order;
  - generic families;
  - the code-point **fallback chain** (the stock collection's 129-entry
    chain is the starting point:
    `src/fonts/collections/open-fonts-collection.fontcfg.json5`).

  Everything else (styles, PostScript names, coverage) is parsed from the
  files at start-up. That is one code path for bundled and user fonts alike,
  and it means no build-time manifest generator.

### 8.3 Protocol behaviour

**`fuchsia.fonts.Provider`** is stable, kept for compatibility and for the
change event.

- `GetTypeface` does family or alias match, then nearest style, then
  code-point fallback via the index's coverage, then the generic chain. The
  response carries the held VMO, duplicated.
- `GetFontFamilyInfo` is implemented.
- `RegisterFontSetEventListener` is **implemented** (the stock server does
  not). It fires `OnFontSetUpdated` after an install or remove.
- The deprecated `GetFont` / `GetFamilyInfo` are answered empty.

**`fuchsia.fonts.experimental.Provider`**:

- `ListTypefaces` returns a stable order: **starred families first** in
  catalog order, then everything else alphabetically. A filter-free request
  lists the whole collection, about 10 pages of 16.
- `asset_id` is stable for the server's lifetime, as the FIDL requires.
- `GetTypefaceById` returns the held VMO, duplicated.

**`camellia.fonts.Manager`** is new, off-axis and privileged. Its argument
for SHELL_ARCHITECTURE.md §3i: font bytes are a system service, not
compositing. It has no unprivileged half; reading fonts *is* the two
platform protocols. A first cut:

```fidl
library camellia.fonts;
closed protocol Manager {
    /// Validates (parses every face; rejects anything that fails or is not
    /// OpenType/TrueType/collection), copies into the server's storage,
    /// indexes, then fires OnFontSetUpdated.
    strict Install(resource struct { name string:128; file fuchsia.mem.Buffer; })
        -> (struct { families vector<string:128>:64; }) error InstallError;
    strict Remove(struct { family string:128; }) -> () error RemoveError;
    /// Installed (removable) families, for the Settings page.
    strict ListInstalled() -> (struct { families vector<string:128>:256; });
};
```

Bundled families cannot be removed. A user font that duplicates a bundled
family name is refused rather than allowed to shadow it, which also stops a
font from impersonating the UI face.

### 8.4 `camellia_fonts` v2, the client

- At bootstrap, one `ListTypefaces` walk becomes `push_face_info` per entry.
  The fields map as follows:

  | `FaceInfo` field | Taken from |
  |---|---|
  | `families` | `family` |
  | `style` / `weight` / `stretch` | `Style2` |
  | `monospaced` | generic family == `MONOSPACE` |
  | `post_script_name` | synthesised: family, minus spaces, plus style (keeps the `"Emoji"` test true) |
  | `source` | `LazyVmo { asset_id, font_index }` |

- On a face's first `as_ref()`: a synchronous
  `GetTypefaceById(asset_id)` through a `ProviderSynchronousProxy` that the
  source holds, then a read-only map (K2's `FontData::map_vmo`).
- **That synchronous call is safe.** `as_ref()` runs on the iced main thread
  (winit path) or inside the WM's raster. Neither waits on the fasync
  executor for it, and the server is ours. If the call fails, the source
  maps an empty slice: the face becomes unparseable, fontdb and cosmic-text
  skip it, and the result is tofu, not a panic.
- On `OnFontSetUpdated`: re-list, push the new faces, remove the gone ones,
  and **bump the iced `FontSystem` version** so paragraph caches invalidate.
  Today only `load_font` bumps it, and K2 §8.4 deliberately avoided
  `load_font` because it copies.
- **Fallback:** the single global `FontSystem` keeps cosmic-text's unix
  fallback list. The aliases make it resolve (§5), so no `Fallback` impl and
  no `unicode-script` dependency are needed.

### 8.5 The font choice and the picker

- **Where the choice is stored:** a `fonts` section in `camellia_settings`:
  - interface family and weight;
  - monospace family and weight;
  - the **starred** list (the user can star; catalog defaults otherwise).

  It is edited with `ConfigManager.Set` like any other setting.
- **How it is published to everything that draws:** as a new typed
  `ThemeSnapshot.fonts` field. `Theme` is the one stream already routed to
  every libcosmic client and the WM. `Config` reaches only the WM and the
  shell (`fidl/camellia.settings/settings.fidl:36-42`).
- **Client side:** a fork edit beside `cosmic::theme::fuchsia`, a toolkit
  source that writes `COSMIC_TK.interface_font` / `monospace_font` (the dead
  `watch_config::<CosmicTk>` path, `src/app/cosmic.rs:629`).
- **WM side:** `ChromeFonts` replaces its hard-coded
  `set_sans_serif_family("Roboto")` with the same field, so SSD and CSD text
  stay one family (C2 §11).
- **The picker** is a Settings page. It reads the whole collection with
  `ListTypefaces` (already starred-first) and splits it at the starred list
  from `ThemeSnapshot.fonts`. Previews render through lazy registration,
  mapping only the families on screen. **Installed** fonts come from
  `Manager.ListInstalled`, plus an install button.

### 8.6 Removing per-binary duplication

Once the server is the established source, gate libcosmic's
`EMBEDDED_FONTS` / `preload_fonts()` and iced's Fira Sans off on Fuchsia
(`cfg(target_os = "fuchsia")`, two fork edits, blessed). That saves about
2.1 MB per app binary. The degraded path keeps working: the WM keeps its
packaged Roboto floor, and an app whose server is unreachable shows
cosmic-text's last face rather than panicking. The empty-database panic
K2b §8(c) found must be re-checked for apps once the embedded faces are
gone.

### 8.7 Performance and security summary

- **Launch:** about 10 round trips for `ListTypefaces` plus 0.07 ms to push,
  against today's 5 `GetTypeface` round trips and mappings.
- **Steady state:** one lazy map per face actually drawn.
- **Memory:** zero private font bytes (§4.1), and one server-held VMO per
  file.
- **Hazard:** the first uncovered code point costs about 10 ms on FEMU,
  once per process (§4.2). Measure it on the NUC. If it bites there,
  coverage-aware fallback becomes a cosmic-text fork task.
- **Security:**
  - User font files are untrusted. The server parses them first, inside its
    own sandbox, and clients parse with memory-safe Rust (ttf-parser,
    skrifa, swash).
  - Clients get `READ | MAP` only.
  - `Manager` is routed to `#privileged` only.
  - The server uses no capabilities beyond its own `/pkg` and `/data`.

## 9. Follow-on tasks (into ROADMAP_WM.md Epic K)

- **K4a — Camellia font server (bundled fonts).**
  - Scope: the component, catalog, index, the two platform protocols, and
    session routing; the collection of §8.2.
  - Acceptance: the probe's coverage pass shows zero notdef for all 25
    scripts, served through the FIDL; NUC cold numbers.
- **K4b — `camellia_fonts` v2: lazy, whole-collection registration.**
  - Scope: the WM and both runtimes switch from `FontPlan` to
    list-plus-lazy.
  - Acceptance: an app maps only the faces it draws, and a Hebrew title
    renders in both SSD and CSD.
  - Depends on K4a.
- **K4c — Font choice and starred list.**
  - Scope: the `fonts` settings section, `ThemeSnapshot.fonts`, the toolkit
    source fork edit, and `ChromeFonts` following it, live.
  - Depends on K4b.
- **K4d — User-installed fonts.**
  - Scope: `camellia.fonts.Manager`, validation, `OnFontSetUpdated`, client
    re-list and the iced version bump, and the Settings install button.
  - Depends on K4a and K4b; storage moves with Epic S.
- **K4e — Drop embedded fonts on Fuchsia** (§8.6). Depends on K4b.
- **K5** (unchanged) measures the §7 shortlist. **K6** ships the winner
  into K4a's collection and catalog (as the first starred family) and as
  K4c's default.

## 10. The probe

`testing/k4_font_probe` is in `//src/camellia:tests` and runs with
`fx test k4_font_probe --parallel-cases 1 --output`. It packages the
platform collection, about 330 MB of blobs shared with base, so there is
effectively no transfer. Four cases:

- `q1_inventory_and_eager_registration`
- `q3_vmo_identity`
- `q3_lazy_registration`
- `q_script_coverage`

Keep it until K4b lands: its coverage pass becomes K4a's acceptance, pointed
at the real server, and is then folded into `camellia_font_server`'s own
integration test.
