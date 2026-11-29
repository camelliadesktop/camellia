# K4a — The Camellia font server (bundled fonts)

**Status: DONE — built, tested and QA'd on FEMU 2026-10-23.** §7 is the close-out. Spike, measurements and decisions:
[k4_font_architecture.md](k4_font_architecture.md) (cited as K4 §n).
Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic K, **K4a**.

## 1. Goals & Non-Goals

**Goals**

- `camellia_font_server`, a static eager session child, is **the** font
  source for every Camellia client: the WM, the shell fleet, applets and
  `#elements`.
- It serves the platform's existing protocols, so nothing new is needed on
  the client side:
  - `fuchsia.fonts.Provider`: `GetTypeface`, `GetFontFamilyInfo` and
    `RegisterFontSetEventListener`.
  - `fuchsia.fonts.experimental.Provider`: `ListTypefaces`,
    `GetTypefaceById` and `GetTypefacesByFamily`.
- **One VMO object per font file.** Each file is opened once at start-up
  and every response carries `duplicate_handle(BASIC | READ | MAP)` of that
  one VMO (K4 §4.1).
- The collection is **everything** (K4 decision 4):
  - every platform family, plus the five extras in the tree (Arimo, Tinos,
    Cousine, NanumGothic, MTLc3m);
  - plus vendored Noto Sans Lao, Khmer, Myanmar, Sinhala and Latin
    Noto Sans (K4 §3).

  With that, all 25 probe scripts have a face.
- `catalog.ron` carries the only hand-written facts:
  - aliases (K4 §5);
  - starred order;
  - generic families;
  - languages for the CJK regional families;
  - the code-point fallback chain;
  - families excluded from fallback (Material Icons is Private Use Area
    only).
- **Existing K2 clients switch over in this task.** The session offers
  `fuchsia.fonts.Provider` from the new server instead of from the
  platform, so today's `FontPlan` exercises it on day one. The answers must
  be **compatible**: Roboto, Roboto Bold, Roboto Mono, Noto Sans CJK for
  U+4E2D, and Noto Color Emoji for U+1F600.

**Non-goals**

- No client change (K4b).
- No font choice (K4c).
- No user fonts or `camellia.fonts.Manager` (K4d). The listener registry is
  built here; nothing fires it yet.
- No ephemeral or package-resolved fonts, which the stock server's
  `CacheMissPolicy` exists for. Every font is local, so every policy
  behaves like `BLOCK_UNTIL_DOWNLOADED`.
- The deprecated `GetFont` / `GetFamilyInfo` get empty answers.
- The platform's `core/font_provider` is untouched.

## 2. Architecture & Topology

```
camellia_font_server package
  /pkg/data/assets/*.ttf|ttc   platform files via //src/fonts/collections:*-local
                               + local_font_bundle(extras) + vendored fonts/
  /pkg/data/catalog.ron        hints (aliases, starred, generic, languages, fallback)

main.rs   start-up: Catalog::parse -> for each file (sorted, asset_id = position):
            open once (fdio get_vmo_copy), map read-only, Index::add_file (fontdb
            names/styles + skrifa cmap -> CharSet), unmap; keep the VMO
          Index::finish(catalog) -> ordered faces
          serve Provider + experimental.Provider; Inspect root/collection, root/requests
index.rs  pure: Face records, family/alias/name lookup, starred ordering
charset.rs pure: sorted code-point ranges
catalog.rs pure: the RON schema
matcher.rs pure: TypefaceQuery -> Option<FaceId>; ListTypefaces filter
service.rs FIDL glue: tables <-> pure types, VMO duplication, iterator, listeners

camellia_session.cml: child camellia_font_server (eager)
  offer fuchsia.fonts.Provider + fuchsia.fonts.experimental.Provider
        from #camellia_font_server to #elements, #camellia_wm
  (the WM already offers fuchsia.fonts.Provider onward to its collections)
```

### Matching (`GetTypeface`), in order

1. **Exact names.** `postscript_name`, else `full_name`: an exact,
   case-sensitive lookup that ignores everything else.
2. **Family candidates.** If `family` resolves (name or alias, ignoring case
   and spaces), the candidates are that family's faces that cover every
   requested code point. If none qualify and `EXACT_FAMILY` is set, the
   answer is empty.
3. **Fallback candidates.** Otherwise, the first non-empty group wins, among
   faces covering every code point and not marked `fallback: false`:
   1. the `fallback_family` generic's families, in catalog order (when no
      `fallback_family` is given, the requested family's own generic);
   2. the catalog fallback chain;
   3. every remaining face in index order.

   With no code points, step 3 answers the default sans.
4. **Language** narrows a candidate set to faces whose family lists a
   requested language, in preference order, when that set is non-empty.
   This picks the CJK regional face.
5. **Style.** Nearest by width, then slant, then weight, with CSS-style
   weight rules: for 400-500 try up to 500 then lighter, for below 400
   lighter first, for above 500 heavier first. `EXACT_STYLE` requires
   equality.

### `ListTypefaces`

- The order is the index order: starred families in catalog order, then
  every other family alphabetically, and within a family by
  (width, slant, weight).
- Filters are ANDed, exactly as the FIDL says. A family match is exact by
  default, or a substring with `MATCH_FAMILY_NAME_SUBSTRING`; both ignore
  case and consider aliases.
- The iterator hands out 16 per page and then an empty page.

## 3. API & Protocol (FIDL)

No new FIDL. Both protocols are the platform's. `experimental` is
`@available(added=HEAD)`, which in-tree Rust builds against (K4 §2). The
protocol budget is untouched.

## 4. Performance Impact Assessment

- **Start-up:** about 90 files mapped and parsed once. K4 §4.2 measured
  ~5 ms map plus ~0.5 ms parse for 77 files. Coverage (a full cmap walk) is
  extra: CJK has ~65k mappings, budget **< 50 ms** total on FEMU, logged as
  `index built in N ms`. Start-up is eager, so the first app's `GetTypeface`
  does not pay it.
- **Memory:**
  - The server holds about 90 VMO handles that commit nothing (pager-backed
    COW children; K4 §4.1).
  - Parsing touches header, name and cmap pages, shared with every other
    reader.
  - The index is roughly 143 faces x a few hundred bytes, plus charsets as
    ranges: CJK is about 3-5k ranges, so well under 1 MB in total.
- **Per request:** an `O(faces)` scan (143) with a binary search per code
  point. No allocation beyond the response. IPC frequency is a handful of
  calls per process launch.

## 5. Security Threat Model & Sandboxing

- The manifest uses no capabilities beyond its own `/pkg`, logging and
  Inspect, and exposes the two protocols.
- Bundled fonts are build-time inputs. A parse failure skips that file with
  a WARN and never panics: fontdb and skrifa are memory-safe Rust, and an
  error yields no faces.
- Handles are `BASIC | READ | MAP` only. There is no `WRITE`, and the
  rights forbid `SET_PROPERTY`, so a client cannot rename the shared VMO.
- Routing is unchanged in privilege: every consumer already held
  `fuchsia.fonts.Provider`, and `experimental` is read-only metadata.

## 6. Automated testing

- **Unit tests** (pure): `charset` (ranges, contains, from an unsorted
  iterator); `catalog` (the packaged `catalog.ron` parses, with no duplicate
  starred or fallback entries); `index` (alias and space-insensitive lookup,
  starred ordering); `matcher` (`EXACT_FAMILY` / `EXACT_STYLE`, CSS weight
  fallback, code-point fallback order, language narrowing, PostScript name,
  `fallback: false` honoured, empty query gives the default sans).
- **Integration test** `camellia_font_server_tests`: RealmBuilder starts the
  real server, subpackaged with its real collection, and checks:
  1. every catalog family, alias, starred and fallback entry exists in the
     served index (so the catalog cannot rot against the files);
  2. **all 25 K4 scripts**: `GetTypeface{code_points, fallback SANS_SERIF}`
     returns a face whose cmap (parsed client-side with skrifa) covers every
     code point. This is K4a's acceptance;
  3. **K2 compatibility**: `FontPlan::v1()` resolves to the families K2
     expects;
  4. **one VMO per file**: two responses with the same `buffer_id` carry the
     same koid;
  5. `ListTypefaces` pages through everything with starred first, and
     `GetTypefaceById` round-trips.
- **FEMU QA:**
  - The session comes up.
  - The WM log shows K2b's families resolved, and `cosmic_gallery_app`
    renders Latin, CJK and emoji as before.
  - B8 goldens: Roboto is the same blob, so pixels must not move.
  - `ffx inspect show camellia_font_server` shows the collection counts.

## 7. Close-out (2026-10-23)

**Shipped.** `camellia_font_server/` provides the component, `catalog.ron`,
the vendored fonts and `NOTICE`. The session now routes both protocols from
it to `#camellia_wm` and `#elements`, and the WM forwards
`fuchsia.fonts.Provider` to its collections as before. The package is also in
the standalone override's base set (`//local/BUILD.gn`, blessed copy
`third_party_patches/local-BUILD.gn`).

**Tests.**
- 32 unit tests and 5 integration cases, all green.
- `run_all.py` is GREEN: 28/28 packages, 26/26 golden scenarios, after
  re-blessing two crops (see below).
- Every one of the 25 K4 scripts resolves to a face covering every code point
  (`K4a|cov|...`), including the four the platform cannot serve: Lao, Khmer,
  Myanmar and Sinhala.

**Measured on FEMU.**

| What | Value |
|---|---|
| Collection | 103 files, 169 faces, 53 families, 341 MB; listed in 11 pages of 16 |
| Index build, cold at boot | 311 ms |
| Index build, warm restart | 9 ms |
| WM's boot-time fetch | 39 ms |
| Every later client's fetch | 1-2 ms |
| Coverage after a whole session boot | 53 faces walked, 23 distinct sets, 2,893 ranges |

The 23-out-of-53 figure is the interning working. Two answers for one file
carry the **same VMO koid**, with `READ | MAP` rights and no `WRITE` /
`SET_PROPERTY`. `catalog_problems = 0`.

**Deltas from the design.**

1. **Coverage is lazy and interned** (`charset::Coverage`,
   `charset::Interner`). The first build walked every `cmap` at start-up:
   about 47 ms warm, but **550-608 ms cold at boot**, because faulting 103
   files' `cmap` pages competes with everything else booting. It also
   stored 171,011 ranges for 169 faces.
   - My first fix, sharing a walk between faces that share a `cmap`
     *table*, shared nothing (`coverage_sets = 169`). Each regional face of
     a CJK `.ttc` has its **own** `cmap`, because regions map code points to
     different glyphs, even though the code points covered are the same.
     So sets are interned by **content**.
   - Coverage is computed only when a code-point query reaches a face.
     Start-up now costs names and styles only.
   - `Coverage::contains_all(&[])` never computes, so a family-and-style
     query walks nothing.
2. **Inspect** lives under `root/collection` (static counts) and
   `root/requests` (per-request counters plus live coverage stats).
3. **`GetTypefaceById` answers the asset's first face.** The FIDL's
   `TypefaceInfo` carries `font_index` separately, and that is what K4b will
   use.

**The defect this found: the platform has been serving Roboto Black as
Roboto Bold.** Two B8 crops moved, `floating_ssd/title` and
`focus_pair/unfocused_titlebar`: thinner title text, deterministic, with the
glyph positions shifted by sub-pixel amounts.
- **Bisected by routing fonts from the platform again on the same build:**
  bit-exact (`worst=0`) there, and failing here.
- **The two servers' answers differ by one file.** The WM's fetch totals were
  28,953 KiB on the platform and 28,952 KiB from Camellia's server. The
  integration test's per-entry log shows Camellia's server returning exactly
  Roboto-Regular, Roboto-Bold, the CJK `.ttc` and the emoji file.
- **The cause is in the platform's own font manifest**
  (`open-fonts-collection_all.hermetic_assets.font_manifest.json`, generated
  from the prebuilt `fuchsia.font_catalog.json`). It lists
  **`Roboto-Bold.ttf` and `RobotoCondensed-Bold.ttf` at weight 300**. A
  weight-700 request therefore got the nearest heavier face, **Roboto Black
  (900)**, which is the extra 656 bytes.
- **Consequence:** every SSD titlebar since the 2026-08-26 bold fix has been
  drawn in Black.
- **Camellia's server reads the weight from the font file** (OS/2
  `usWeightClass` via fontdb: 700), so titles are now true Bold.
- The two crops were re-blessed **alone**, nothing else moving. It is a
  correctness fix, not a regression. The wrong weight is a platform-catalog
  bug Camellia no longer inherits, and it is not patched out-of-tree.
- **The lesson is K2's again: a font stack degrades silently in every axis,
  including the one you fixed.** The 2026-08-26 fix verified that a bold face
  arrived (stems 1 px to 2 px), not *which* bold face.

**Not done here (by design):**
- no client changes (K4b);
- no user fonts (K4d);
- the listener registry exists but nothing fires it yet.
