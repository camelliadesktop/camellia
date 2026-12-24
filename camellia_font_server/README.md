# camellia_font_server

Camellia's font server (ROADMAP_WM K4a). It is where every Camellia client --
the window manager, the shell surfaces, applets, the Settings application and
every element -- gets its fonts. It speaks the platform's own font protocols,
so a client needs nothing Camellia-specific:

- `fuchsia.fonts.Provider`: `GetTypeface`, `GetFontFamilyInfo`,
  `RegisterFontSetEventListener`. The deprecated `GetFont` and
  `GetFamilyInfo` answer empty.
- `fuchsia.fonts.experimental.Provider`: `ListTypefaces` (paged, 16 per page,
  starred families first), `GetTypefaceById`, `GetTypefacesByFamily`.

It is a static, eager child of `camellia_session`. The session routes both
protocols from it to `#camellia_wm` and `#elements`, and the window manager
offers `fuchsia.fonts.Provider` on to its shell, privileged-application and applet
collections. The platform's `core/font_provider` is untouched and still
serves non-Camellia clients.

Design and measurements: `documentation/k4a_camellia_font_server.md`, with
the spike behind it in `documentation/k4_font_architecture.md`.

## The collection

The collection is the platform's families, minus the ones K8 curated out,
plus what it lacks: 254 files, 320 faces, 69 families (about 429 MB, most of
it CJK; K8).

| Source | What |
|---|---|
| `//src/fonts/collections:*-local` | Every family in the platform's open-fonts collection: Roboto, Roboto Mono, Roboto Slab, Droid, the Noto script faces, Noto Sans/Serif CJK, Noto Color Emoji, Material Icons and the rest. These are the **same blobs** base already holds, so they cost no extra disk. |
| `local_font_bundle("extras")` | Prebuilt files the platform collection leaves out: Arimo, Tinos, Cousine (metric-compatible with Arial, Times New Roman and Courier New, which `camellia_fonts` aliases to them in every client; K8). |
| `fonts/` | Vendored OFL Noto, unhinted TTF from github.com/notofonts: Noto Sans (Latin, Greek, Cyrillic; all eighteen weights and italics since K6c), plus Noto Sans Lao, Khmer, Myanmar, Sinhala, Gurmukhi and Ol Chiki (N5), which no file in the prebuilt tree covers. Checksums are in `fonts/SHA256SUMS`; the licence is `fonts/OFL.txt`; attribution is in `../NOTICE`. |
| `fonts/` (K4e) | Open Sans, Noto Sans Mono and Fira Sans, byte-identical to the copies libcosmic and iced embed upstream, so no application binary carries them. |
| `fonts/` (K6, K6a) | Inter (its two variable files, family "Inter Variable", weight 100-900, K6c) and the IBM Plex superfamily: Plex Sans and Plex Mono complete (all sixteen files each: Thin to Bold plus Text, upright and italic), Plex Sans Arabic, Hebrew, Devanagari and Thai (Light to Bold), Plex Sans JP, KR, SC and TC (Regular and Bold, unhinted OpenType). Licences `fonts/OFL-Inter.txt`, `fonts/OFL-IBMPlex.txt`. The Plex script families are the **companions** `camellia_fonts::companions` puts first in fallback while the interface font is IBM Plex Sans (`documentation/k6_plex_identity.md`); the catalog marks them `fallback: false`, so this server's own fallback order does not include them. |
| `fonts/` (K7a) | The default library: JetBrains Mono (the default monospace), Fira Code, Source Code Pro, Cascadia Code, Source Sans 3, Fira Sans (complete), Lato, Cantarell, IBM Plex Serif, Noto Serif, Source Serif 4, Literata, each with `fonts/OFL-<Family>.txt`. Variable files are stored as `-VF` (`documentation/k7_font_library.md`). |

Everything a font file says about itself (family name, PostScript and full
names, weight, slant, width, coverage) is read **from the file**, with fontdb,
the same parser clients use, so names agree byte for byte. The platform's
manifest is not consulted, which matters: it lists `Roboto-Bold.ttf` at
weight 300 (K4a §7).

### `data/catalog.ron`

These are the only hand-written facts, the ones a file cannot state about
itself:

- `default_sans` -- what an empty query answers with. It must be the first
  starred family.
- `starred` -- families `ListTypefaces` and the font picker list first, in
  order.
- `families` -- per family: `aliases` (other names that resolve to it, such as
  the "Noto Sans Arabic" cosmic-text asks for), `generic` (the generic font
  family), `languages` (BCP-47 tags, used to pick the regional CJK face), and
  `fallback: false` (never answer a code-point fallback, for icon and novelty
  fonts).
- `fallback_chain` -- the order code-point fallback walks.

Names are the family names the files carry (OpenType name ID 16, else ID 1).
Lookup ignores case and whitespace. The integration test fails if any name in
the catalog, or any family in `camellia_fonts::companions::COMPANIONS`, is not
served, so neither can drift from the files.

- `groups` (K7b) -- families a picker shows as one: `(name, members)`.
  Every family not named as a member is a group of its own.
  `camellia.fonts.Manager.ListFamilies` returns the groups, each with the
  scripts its faces cover (measured by `src/groups.rs`'s probe table) and its
  default star.

## How it works

- **One VMO per file.** At start-up every file in `/pkg/data/assets` is
  opened once. Every response carries `duplicate_handle(BASIC | READ | MAP)`
  of that VMO, so every client maps the same object. The pages are the
  blob's, shared system-wide, and committed by nobody.
- **The index** groups faces into families: starred families first, then
  alphabetical, and within a family by width, slant and weight. A face's id
  is its position in that order, so listing is a walk.
- **Coverage is lazy and interned.** A face's `cmap` is walked the first time
  a code-point query reaches it, and identical sets are stored once. A query
  by family and style walks nothing. After a full session boot, 53 of 169
  faces have been walked, and they collapse into 23 distinct sets.
- **`GetTypeface` resolution** works in five steps:
  1. An exact PostScript name or full name wins outright.
  2. Otherwise, the requested family's faces that cover every code point.
  3. Otherwise (unless `EXACT_FAMILY`), fallback, in this order:
     families made for a requested language; the requested generic's
     families; the catalog chain; then every face.
  4. Language narrowing.
  5. The nearest style: width, then slant, then CSS weight rules.
     `EXACT_STYLE` refuses an approximation.

## Inspect

```sh
ffx inspect show camellia_font_server
```

- `root/collection`: `files`, `faces`, `families`, `bytes`,
  `index_build_ms`, `starred_families`, `catalog_problems`. The last should
  be 0; any problem is also logged as a WARN.
- `root/requests`: `get_typeface_total`, `get_typeface_misses_total`,
  `list_typefaces_total`, `get_typeface_by_id_total`, `font_set_listeners`,
  plus live coverage: `coverage_faces_computed`, `coverage_sets`,
  `coverage_ranges`.

Start-up logs one line, `index built in N ms: ...`. On FEMU it reads about
311 ms at a cold boot and about 9 ms on a warm restart.

## Adding a font

1. If it is in `//prebuilt/third_party/fonts` (listed in
   `fuchsia.font_pkgs.json`), add its file name to `extras` in `BUILD.gn`.
   Otherwise, vendor it into `fonts/`: add it to the `vendored` resource,
   append its checksum to `fonts/SHA256SUMS`, and add a `NOTICE` entry. Ship
   it **unmodified**: some open fonts (Inter, for one) reserve their name for
   unmodified files.
2. Give it a `families` entry in `catalog.ron` if it needs aliases, a generic
   family or languages, or must stay out of fallback. Add it to `starred` or
   `fallback_chain` if it belongs there.
3. If you are not sure of its family name, read it from the file; that name
   is the one to use.
4. Run the tests. `every_catalog_name_is_served` catches a misspelled name.

User-installed fonts are K4d and are not supported yet.

## Tests

```sh
fx test camellia_font_server_unittests            # pure: charset, catalog, index, matcher, parsing
fx test camellia_font_server_integration_tests    # the real server and collection, over FIDL
```

The integration test checks these, and they are K4a's acceptance:

- every one of 25 scripts resolves to a face covering every code point;
- the K2 `FontPlan` still resolves to Roboto, Roboto Bold, Roboto Mono, Noto
  Sans CJK and Noto Color Emoji;
- two answers for one file carry the same VMO koid, with read-only rights;
- every catalog name is served;
- the whole collection pages out, starred first;
- **K4b:** the production client path (`camellia_fonts::fetch_library` +
  `install`, then cosmic-text) shapes all 25 scripts with zero notdef, mapping
  fewer files than it lists.

## Source

| Path | Role |
|---|---|
| `src/main.rs` | Start-up (load, parse, index), Inspect, serving. |
| `src/service.rs` | FIDL glue: request and response conversion, VMO duplication, the listing iterator, listeners. |
| `src/matcher.rs` | Pure `GetTypeface` resolution and `ListTypefaces` filtering. |
| `src/index.rs` | Pure: faces, families, name and alias lookup, list order. |
| `src/catalog.rs` | The `catalog.ron` schema and its consistency checks. |
| `src/charset.rs` | Coverage as ranges, the lazy `Coverage`, the content `Interner`. |
| `src/font_file.rs` | What a file says about itself (fontdb names and styles, skrifa coverage). |
| `tests/integration.rs` | The integration test. |
