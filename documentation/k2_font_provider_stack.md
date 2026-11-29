# K2 — Font stack via `fuchsia.fonts.Provider` (apps + shared client)

**Status: DONE — built, unit-tested, and QA'd on FEMU 2026-08-22.** §5 carries
the measured numbers, §7 the QA record, and §8 every delta from the pre-build
design.

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic K, **K2**. Companion:
[k2b_wm_chrome_font.md](k2b_wm_chrome_font.md) (the WM consumer of the same
client library). Prerequisite for C1 (chrome text) and Epic E (shell fleet).

## 1. Goals & Non-Goals

**Goals**

- Latin + CJK + emoji render in libcosmic/iced apps with **no tofu** for
  common scripts, by fetching typefaces from the platform's
  `fuchsia.fonts.Provider` (open-fonts collection: Roboto, Roboto Mono,
  Noto Sans CJK, Noto Color Emoji — verified shipped and routed) instead of
  embedding them.
- One small, shared, unit-tested client crate — **`camellia_fonts`** — used
  by `winit_fuchsia_runtime`, `iced_fuchsia`, and (K2b) `camellia_wm`, so the
  fetch/cache/dedup logic exists exactly once.
- Keep the small embedded Latin + icon fonts as the always-available floor;
  provider fonts are additive.

**Non-Goals**

- No font *settings* UI or live font switching (family/size choice is the
  theme's job — G3). No per-app font embedding of CJK/emoji (the anti-goal).
  No text shaping changes — cosmic-text already handles fallback once the
  faces are in its database. No new FIDL.

## 2. Architecture & Topology

```
┌────────────────────────────────────────────────────────────────────┐
│ platform: fuchsia.fonts.Provider (font_provider component)         │
│   GetTypeface(TypefaceRequest{family, code_points, flags,          │
│                fallback_family}) → TypefaceResponse{               │
│                buffer: fuchsia.mem.Buffer (VMO), buffer_id,        │
│                font_index}          (verified provider.fidl)       │
└──────────────────────────────┬─────────────────────────────────────┘
                               │ 1 FIDL call per needed family, at startup
                               ▼
┌────────────────────────────────────────────────────────────────────┐
│ //src/camellia/camellia_fonts  (NEW small lib crate)               │
│                                                                    │
│  pure core (off-device testable):                                  │
│    plan_requests(&FontPlan) -> Vec<TypefaceQuery>                  │
│    FontCache: dedup by buffer_id (the FIDL's own identity key);    │
│      buffer_id -> Arc<Vec<u8>>; (query -> (buffer_id, font_index)) │
│  fuchsia adapter:                                                  │
│    async fetch_all(provider_proxy, plan) -> Vec<LoadedFace>        │
│      LoadedFace { bytes: Arc<Vec<u8>>, font_index: u32 }           │
│      (maps each VMO once: read buffer.size bytes from buffer.vmo)  │
└──────────────────────────────┬─────────────────────────────────────┘
                               │ LoadedFace bytes
              ┌────────────────┴───────────────────┐
              ▼                                    ▼
  winit_fuchsia_runtime::bootstrap()      iced_fuchsia (same seam)
  → cosmic-text FontSystem:               → iced_graphics load_font(
    db_mut().load_font_source(              Cow::Owned(bytes))
      fontdb::Source::Binary(bytes))        (verified in the forks)
  before cosmic::app::run consumes it
```

**Font plan (what we fetch, v1 — fixed):** four entries — `sans-serif`
(→ Roboto), `monospace` (→ Roboto Mono), one CJK probe (`code_points`
containing a representative CJK ideograph so the server selects Noto Sans
CJK), and one emoji probe (representative emoji → Noto Color Emoji). The two
Latin faces are asked for **by family name**; CJK and emoji are asked for **by
code point only**, so the server's own fallback configuration — not a
hardcoded family string on our side — picks the face.
`TypefaceRequestFlags` is empty (fallback enabled — the server does family
fallback for us, verified `provider.fidl`). The plan is a plain struct so G3
can later derive it from the theme's `FontConfig`; §4a explains why it is a
fixed four rather than "everything".

**Load point.** Fonts must be in the `FontSystem` **before** the first
layout: in `bootstrap()` for the cosmic path (it already runs before
`cosmic::app::run`, which is the FIFO contract) and in `run_program` setup
for `iced_fuchsia`. Startup-blocking by design — a first frame drawn without
CJK would flash tofu; measured budget in §5.

## 3. Design decisions

1. **Dedup by `buffer_id`.** The FIDL guarantees identical `buffer_id` ⇒
   identical bytes (verified doc comment). Noto Sans CJK is large; the WM and
   every app each map it once per process — `Arc` inside a process, and
   blobfs/VMO COW keeps physical memory shared across processes.
2. **Fetch once at startup, no re-fetch.** Font sets change only with the
   system image; live re-query is G3b's problem if ever.
3. **Graceful degradation.** Provider unreachable / family miss ⇒ WARN once
   and continue on embedded fonts (tofu for CJK, app still usable). The
   capability is `availability: optional`-friendly; no panic paths.
4. **Map the VMO read-only; copy only as a fallback.** *(Revised during the
   build — the original decision was "read into a `Vec`, fonts are a few MB".
   They are not: the open-fonts collection answers the CJK probe with the
   19.5 MB `NotoSansCJK-Regular.ttc` and the emoji probe with the 9.9 MB
   `NotoColorEmoji.ttf`. The copy version was built and measured first, and
   cost **28.8 MB of heap and 213 ms** per process on FEMU — over this task's
   own 150 ms budget on its own, and exactly the per-process font payload K2
   exists to avoid. See §5 for both sets of numbers.)*
   `camellia_fonts::FontData` therefore maps `buffer.size` bytes of
   `buffer.vmo` with `PERM_READ | ALLOW_FAULTS | REQUIRE_NON_RESIZABLE` and
   hands out a `&[u8]` over the mapping. `ALLOW_FAULTS` is required because
   the provider's VMOs come from `File.GetBackingMemory` on a blob and are
   pager-backed; that also rules out `mapped_vmo::ImmutableMapping`, whose
   `ZX_VMO_CHILD_SNAPSHOT` is unsupported on pager-backed VMOs. Pages fault in
   on demand (`fontdb` touches only each file's `name` tables at load), and
   the physical pages are shared with every other process mapping the same
   blob. The safety argument for the one `slice::from_raw_parts` is recorded
   at the call site: the mapping is read-only, non-resizable, unmapped only in
   `Drop`, and views a blobfs blob, which is immutable once written. A VMO the
   kernel refuses to map still yields a face, via a `vmo.read` copy.

## 4. API & Protocol design

No new FIDL (platform protocol only; budget untouched). Manifest changes,
all inside `//src/camellia` (no bless needed):

- `winit_fuchsia_runtime`-based app manifests + `hello_world_app`: add
  `use fuchsia.fonts.Provider` (already offered to `#elements` by
  `camellia_session.cml:97` — verified — and by the stock workbench session).

Crate API (public surface, kept minimal):

```rust
pub struct FamilySpec {                  // one GetTypeface call
    pub label: String,                   // for logs / LoadedFace::label
    pub family: Option<String>,          // None => the server's fallback chain decides
    pub code_points: Vec<u32>,           // the CJK / emoji probes
    pub fallback_family: Option<fidl_fuchsia_fonts::GenericFontFamily>,
}
pub struct FontPlan { pub families: Vec<FamilySpec> }  // v1: Default = the fixed plan
pub fn plan_requests(plan: &FontPlan) -> Vec<fidl_fuchsia_fonts::TypefaceRequest>;

pub struct FontData(/* mapped VMO, or owned bytes */);  // impl AsRef<[u8]> + Send + Sync
pub struct LoadedFace {
    pub label: String,
    pub data: std::sync::Arc<FontData>,  // coerces to fontdb's Arc<dyn AsRef<[u8]> + ..>
    pub font_index: u32,
    pub buffer_id: u32,
}

pub async fn fetch_all(provider: &ProviderProxy, plan: &FontPlan) -> Vec<LoadedFace>;
pub async fn connect_and_fetch(plan: &FontPlan) -> Vec<LoadedFace>;

// Did we get the family we asked for? See "Verifying what came back" below.
pub fn verify_family(spec: &FamilySpec, registered: &[String]) -> Option<String>;
// Both are infallible-by-degradation: misses are logged and skipped, and a FIDL
// transport error (the usual shape of "capability not routed") warns **once** and
// abandons the rest of the plan rather than repeating itself per entry.
```

Consumers install the result into the process-global font system that both
render paths shape against — `iced_graphics::text::font_system()`, which the
libcosmic fork and `iced_fuchsia` share (there is one `iced_graphics` in the
tree, the libcosmic fork). `winit_fuchsia_runtime::fonts` and
`iced_fuchsia::fonts` are the two ~20-line seams; both go through
`raw().db_mut().load_font_source(Source::Binary(face.data.clone()))` rather
than `FontSystem::load_font`, which takes a `Cow<'static, [u8]>` and would
force a second copy of every face. Registering a `.ttc` registers every face
inside it, so the per-language families cosmic-text's own fallback list asks
for by name ("Noto Sans CJK SC", "... JP") all resolve from the one buffer.

### Verifying what came back

`GetTypeface` answers a **query, not a demand**. The server is free to satisfy
`family: "Roboto Mono"` out of the `Monospace` generic family with some other
face, and `TypefaceResponse` carries no family name at all — only a buffer, a
`buffer_id` and a `font_index`. So nothing in the fetch path can tell whether
the plan was honoured or quietly substituted.

The families a file registers under only become visible once something parses
it, which `camellia_fonts` deliberately cannot do — it has no `fontdb`
dependency, and that is what keeps it linkable from the raw Flatland
compositor (K2b). The check is therefore a pure function over names,
[`verify_family`], with the caller supplying the `registered` list it just got
back from `load_font_source`. Each install seam logs, per plan entry, the
families the file landed under, and `WARN`s on a mismatch:

```
camellia fonts: 'sans-serif' -> [Roboto] (1 face(s))
camellia fonts: 'monospace'  -> [Roboto Mono] (1 face(s))
camellia fonts: 'cjk'        -> [Noto Sans CJK JP, Noto Sans CJK KR, Noto Sans CJK SC,
                                 Noto Sans CJK TC, Noto Sans CJK HK, Noto Sans Mono CJK JP,
                                 ...] (10 face(s))
camellia fonts: 'emoji'      -> [Noto Color Emoji] (1 face(s))
```

Matching is case-insensitive (family names come from the font's `name` table),
and entries that name no family — the CJK and emoji probes, which delegate to
the server's fallback chain on purpose — are skipped rather than reported.

The `cjk` line above is also the clearest demonstration of why the plan
registers whole collections: one 19.5 MB `.ttc` yields the ten per-language
families cosmic-text's fallback list asks for by name.

## 4a. Which fonts can an app use?

Recurring question, so the answer lives here rather than in a chat log.

**What the platform has.** The prebuilt font tree is 92 files / ~326 MB;
`workbench_eng` ships the **open-fonts collection**, 46 families in the
catalog: the Roboto family (Sans/Condensed/Slab/Mono), Droid, the Noto
non-Latin sans faces (Arabic, Hebrew, Thai, the Indic set, …), Noto Sans and
Noto Serif CJK as multi-language `.ttc`s, Noto Color Emoji, and the Noto
Symbols faces. `font-server` owns all of them; Camellia packages **zero** font
bytes.

**What an app can select.** Any family that is in the `fontdb` — i.e. the four
this plan fetches, plus the small embedded floor. Selection itself is trivial
once the bytes are there:
`iced_core::Font::with_name("Roboto Mono")`, `cosmic::font::mono()`, or the
app's default-font setting. Ask for a family that was never fetched and you
get fallback, not that family. Adding one is a `FamilySpec` in
`FontPlan::v1()` — a few lines, one round-trip, and (for a Latin face) ~150 KB
and single-digit milliseconds.

**Why not just load all 46.** Two reasons, one hard and one economic:

1. **`fuchsia.fonts.Provider` has no enumeration method.** You can look a
   family up by name (`GetFontFamilyInfo`) or match a query
   (`GetTypeface`), but nothing lists what exists — verified against
   `font_provider.fidl`. "All fonts" would therefore mean hardcoding the 46
   family names out of the manifest, which then silently rots against any
   platform font-set change. There is no dynamic form of this.
2. **The cost is in `fontdb` registration, not in the fetch.** Mapping is
   ~1 ms per file regardless of size, but registering a source parses the
   `name` table of *every* face in it. The CJK `.ttc`s are 5 languages × 7
   weights each, and the collection carries Sans + Serif + Mono sets of them
   — hundreds of faces, parsed by **every process at every launch**, for
   faces almost none of them draw. A bigger database also makes every
   fallback walk longer. Today's four files cost ~12 ms; the whole collection
   would be a different order of magnitude.

**So the model is "load what is asked for", not "load everything"** — and
deciding what is asked for is **G3's** job, not K2's. G3 owns the font
*choice* (`FontConfig`: family, size, mono family) and can derive a per-app
`FontPlan` from it, which is precisely why `FontPlan` is plain data with no
behaviour attached. Until G3 lands, the plan is a code change rather than a
runtime setting, and that is the intended state.

**Monospace was added to v1 on 2026-08-22** rather than deferred to G3: it is
~123 KiB and ~0 ms measured, and cosmic-edit (LIBCOSMIC_APPS_PLAN) needs a
real mono face rather than a fallback. It is the one family with a known
near-term consumer; the rest wait for G3.

**Where the Latin floor actually comes from (corrected 2026-08-22).**
libcosmic's `CosmicTk` defaults name `SANS_FAMILY_DEFAULT = "Open Sans"` and
`MONO_FAMILY_DEFAULT = "Noto Sans Mono"` (`libcosmic/src/config/mod.rs`), and
Fuchsia ships neither as a Latin face — the platform's Latin monospace is
Roboto Mono, and "Noto Sans Mono" exists there only inside the CJK `.ttc`.
That does **not** leave them unresolved, because libcosmic carries its own:
`preload_fonts()` (`libcosmic/src/app/mod.rs`) `include_bytes!`-embeds Open
Sans in five weights and Noto Sans Mono in two — ~2.1 MB — and loads them into
the same process-global `FontSystem` at `cosmic::app::run` time. Both defaults
therefore resolve **by name**, from embedded faces, and the gallery's
proportional text is Open Sans. `iced_graphics`'s own Fira Sans + Iced-Icons
are in the same database (the `fira-sans` feature is on), which is what
`hello_world_app` uses on the iced path.

So the split is clean and there is no latent fallback hazard here: the Latin
floor is embedded per binary, and **K2's job is the part that must not be
embedded** — CJK, emoji, and the platform's own Roboto/Roboto Mono. An app
that asks for `Font::with_name("Roboto Mono")` gets K2's fetched face; one
that asks via `cosmic::font::mono()` gets libcosmic's embedded Noto Sans Mono.
Two different faces, both matched properly.

**The G3 angle that does remain:** which of those an app *should* use is a
theme decision, not an accident of what happens to be loaded, and ~2.1 MB of
embedded Latin per binary is a cost worth revisiting once the provider is the
established source. Both belong to G3's `FontConfig` work, not to K2. The
WM is the one component with no embedded faces at all — see K2b, which sets
cosmic-text's generic-family defaults explicitly for exactly this reason.

## 5. Performance Impact Assessment

Budget: **≤ 150 ms added to app launch on FEMU**, traced as the
`camellia:fonts_fetch` duration span and logged as a one-line summary.

**Measured on FEMU (`workbench_eng.x64`, `cosmic_gallery_app` under
`camellia_session`), process start → first `Resizing surface`:**

| Build | fetch | fontdb register | launch | vs. baseline |
|---|---|---|---|---|
| pre-K2 baseline | — | — | 62 ms | — |
| K2, VMO **copied** (first cut, 3 faces) | 213 ms | ~10 ms | 317 ms | **+255 ms ✗** |
| K2, VMO **mapped** (3 faces) | 2 ms | 14 ms | 86 ms | **+24 ms ✓** |
| K2, VMO mapped, **+ monospace** (as landed, 4 faces) | 1 ms | ~14 ms | 72 ms | **+10 ms ✓** |

The copy version broke the budget by itself, which is what drove design
decision #3.4's revision. With the mapping, the fetch is four FIDL round-trips
and four `zx_vmar_map`s; the residual ~14 ms is `fontdb` parsing the `name`
tables of the four files (which faults in only those pages) — and it is that
per-face parse, not the fetch, that makes "load the whole collection"
untenable (§4a). Adding the monospace face moved the fetch total from 28.8 MB
to 28.9 MB and cost no measurable time. Warm-provider launches measure lower
still (`hello_world_app`: 0 ms fetch, 3 ms register).

**One caveat on cold boot:** the *first* app launched after a device boot also
pays for `font-server`'s own lazy start and manifest parse — measured 104 ms
for the fetch in that case, versus 1–5 ms once the server is up. That is
platform start-up being attributed to whoever asks first, not a cost this
design adds.

- **Steady state:** zero — after load it is ordinary cosmic-text shaping;
  no per-frame work, no allocations on the render path. Glyph pages fault in
  from the shared blob on first use.
- **Memory:** **zero private bytes** for the 28.9 MB of typefaces. Measured
  with `ffx profile memory` on a running `cosmic_hello_app`: 4.08 MiB private
  committed for the whole process, with the font (and executable) pages
  showing up under shared `[blobs]`. The copy version would have added
  ~28.9 MB of private heap **per process**, which for a shell fleet of
  ~8 processes is ~230 MB of pure duplication. `buffer_id` dedup keeps a
  process to one mapping per distinct file even when several plan entries
  resolve to the same one.

## 6. Security Threat Model & Sandboxing

- Least privilege: apps gain exactly one read-only platform capability
  (`fuchsia.fonts.Provider`); no filesystem access is added (contrast: the
  icons dir route). Font bytes are parsed by cosmic-text/ttf-parser (memory-
  safe Rust) — the parser attack surface is unchanged from the embedded-font
  status quo, and the provider serves only system-image fonts.
- The mapping added in §3.4 does not widen the surface: it is
  `PERM_READ`-only, non-resizable, and views an immutable blobfs blob, so no
  writable alias exists; the process's own executable is demand-paged from
  the same blobfs, so the fault-on-read failure mode is not a new class.
- The WM consumer's routing is covered in K2b.

## 7. Automated testing instructions

**Unit** — 17 cases in `camellia_fonts` plus 6 in `winit_fuchsia_runtime`;
run: `fx test camellia_fonts_tests winit_fuchsia_runtime_tests`. All green
(2026-08-22).

1. `plan.rs` (8) — the v1 plan is sans + mono + CJK + emoji and the chrome
   plan (K2b) is sans + CJK + emoji; entries shared by both plans are
   byte-identical, so the app and WM plans cannot drift apart and stop sharing
   blobs; requests carry the right family / code points / `fallback_family`;
   `EXACT_FAMILY` is never set (it would defeat server-side fallback); custom
   plans round-trip; and `verify_family` accepts the requested family
   (case-insensitively, and from any entry of a multi-family file), reports a
   substituted one, and stays silent for the code-point probes.
2. `cache.rs` (5) — two responses sharing a `buffer_id` yield one
   pointer-equal `Arc` and the read closure runs once; distinct ids stay
   apart; a failed read caches nothing and can be retried; a mapped VMO reads
   back its bytes truncated to `buffer.size` (not the page-rounded VMO size);
   a zero-length buffer degrades to empty owned bytes.
3. `fetch.rs` (6) — against a local
   `create_proxy_and_stream::<ProviderMarker>` serving canned VMOs: bytes and
   plan order round-trip; one `buffer_id` shared by two entries is read once
   while each entry keeps its own `font_index`; a missing family is skipped
   and later entries still load; a closed channel degrades to an empty result;
   a provider that dies mid-plan keeps what it already served. These own
   a local three-entry plan rather than `FontPlan::v1`, so they test fetch
   mechanics and stay stable as the shipped plan grows; a sixth runs the
   *shipped* plan end to end and asserts every entry issues exactly one
   request and yields exactly one face — that is the guard against an entry
   being added to `v1()` and silently dropped by the fetch loop.

4. **Family resolution, in `winit_fuchsia_runtime::fonts`** (6) — the tests
   that settle "is the gallery's mono line really Roboto Mono?", run on the
   app path where the question lives, against a local `fontdb` rather than the
   process-global one:
   - `roboto_mono_registers_under_the_name_the_plan_requests` — the platform's
     file for the `monospace` entry registers as family "Roboto Mono" and is
     flagged `monospaced`, and `verify_family` agrees.
   - `roboto_mono_and_noto_sans_mono_resolve_to_distinct_faces` — **the
     decisive one.** With both faces in one database — exactly a libcosmic
     app's state after K2, since libcosmic embeds Noto Sans Mono and K2
     fetches Roboto Mono — the two names must resolve to two different face
     IDs. If they collapsed, the gallery's visual probe would be meaningless.
   - `an_unloaded_family_does_not_resolve` — `fontdb` does no implicit
     fallback, which is what makes the assertion above meaningful;
     cosmic-text's fallback chain is a separate layer above it.
   - plus `registered_families` dedup/ordering and `plan_spec` totality.

**On-FEMU QA — run 2026-08-22, all passed.**

```bash
fx build && fx serve   # then:
ffx session add fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
```

1. **No tofu.** `cosmic_gallery_app` gained a probe label reading
   `Latin ABC` + `\u{4f60}\u{597d}\u{4e16}\u{754c}` + `\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}` +
   two emoji. Screenshot confirms real Simplified-Chinese and Japanese glyphs
   and **colour** emoji (the tiny-skia renderer takes cosmic-text's
   `SwashContent::Color` path), with no `.notdef` boxes. Kept for B8's golden
   set when that harness lands.
2. **Logs.** `ffx log --filter cosmic_gallery dump | grep -i font` shows
   `camellia_fonts: fetched 4/4 typefaces (4 distinct buffer(s), 28930 KiB)
   in 1 ms` followed by `camellia fonts: 4 typeface file(s) registered with
   cosmic-text`, and no new WARNs. (Two WARNs near it — `failed to get system
   locale` and `Fallback to loading from known font dir paths` — are
   cosmic-text's own and predate K2; they come from `FontSystem::new`, which
   is now first triggered by our load.)
3. **Monospace.** The gallery carries a three-line probe at 34 px: two lines
   of the same character count in an explicit `Font::with_name("Roboto Mono")`,
   which align column-for-column, and a third in `cosmic::font::mono()`, which
   resolves to libcosmic's *embedded* Noto Sans Mono. All three render
   fixed-pitch, and at 34 px the two faces are plainly different — Roboto
   Mono's `0` is a plain oval, Noto Sans Mono's is slashed. **At the original
   18 px they were indistinguishable by eye**, which is precisely why the
   per-entry family logging above exists: the eye is not a reliable check
   here, and the log and the unit tests are.
4. **Family log.** `camellia fonts: 'monospace' -> [Roboto Mono]` and the
   three sibling lines confirm the provider honoured every named family; no
   substitution warnings.
5. **Both render paths.** `hello_world_app` (iced 0.14 / `iced_fuchsia`)
   logs the same summary, confirming the second seam.
6. **Kill-switch drill.** Removing the `use fuchsia.fonts.Provider` block
   from `cosmic_hello_app.cml` and rebuilding: the app launches and renders
   normally from the embedded Latin floor, with **exactly one** camellia WARN
   (`fuchsia.fonts.Provider unusable at 'sans-serif' (... NOT_FOUND); ...`)
   next to component manager's own routing warning. Manifest restored and
   re-verified afterwards.

**Acceptance (ROADMAP_WM.md K2):** Latin + CJK + emoji render ✅; no tofu for
common scripts ✅; unit suite green ✅; degradation path verified ✅.

## 8. Close-out — deltas from the pre-build design (2026-08-22)

1. **VMO mapping replaced the VMO copy** (§3.4, §5). The only substantive
   design change, and it was driven by measurement, not taste: the copy was
   built, run, and found to cost +255 ms and 28.8 MB per process. Both the
   old and new numbers are in §5 so the decision stays auditable.
2. **`connect_to_protocol` succeeds even when the capability is unrouted.**
   The namespace open is asynchronous, so an absent
   `use fuchsia.fonts.Provider` surfaces as an epitaph
   (`ClientChannelClosed { NOT_FOUND }`) on the *first* `GetTypeface`, not as
   a connect error. `fetch_all` therefore treats a FIDL transport error as
   terminal for the whole plan and warns once; without that the degradation
   path logged the same failure three times. This is the same class of trap
   E0 hit (a routed offer is not enough — the element must also `use` it).
3. **Only one `iced_graphics` exists in the tree** — the libcosmic fork,
   shared by `iced_fuchsia`. So both render paths feed the *same* global
   `FontSystem`, and the two runtime seams are byte-identical rather than two
   different integrations.
4. **`load_font_source`, not `FontSystem::load_font`.** iced's wrapper takes
   `Cow<'static, [u8]>` and would copy each face into a fresh `Arc`, undoing
   both the mapping and the `buffer_id` dedup. The trade-off is that
   `iced_graphics::text::FontSystem::version()` is not bumped; harmless here
   because the load completes before any text is shaped, but a *later*
   registration would not invalidate iced's paragraph cache. That is the
   reason the load stays start-up-blocking rather than becoming a background
   task — noted for anyone tempted to move it off the critical path.
5. **Registering the CJK `.ttc` registers every face in it**, so the
   per-language families cosmic-text's unix fallback list names ("Noto Sans
   CJK SC" for Han, "... JP" for Hiragana/Katakana) resolve from the single
   19.5 MB buffer, and "Noto Color Emoji" from the emoji buffer. This is why
   a three-entry plan is enough for the acceptance text.
6. **`camellia_fonts` deliberately links no cosmic-text/fontdb/iced.** It
   deals in `Arc<FontData>`, which coerces to fontdb's
   `Arc<dyn AsRef<[u8]> + Send + Sync>` at the call site. K2b can therefore
   reuse it in the WM without dragging a widget toolkit into a raw Flatland
   compositor, which is that task's explicit architecture guard.
7. **Monospace joined the plan (2026-08-22, after the first close-out).**
   `v1()` is now four entries, not three: Roboto Mono was pulled forward out
   of G3 because it is ~123 KiB and ~0 ms measured and cosmic-edit needs a
   real mono face rather than a fallback. Adding it also motivated §4a and the
   `the_shipped_plan_fetches_every_entry` test, so the next family added
   cannot be silently dropped.
8. **`GetTypeface` substitution is invisible without a check** — added after
   the first QA pass, when the gallery's three mono lines looked identical at
   18 px and neither the logs nor the code could say whether
   `Font::with_name("Roboto Mono")` had actually got Roboto Mono. The response
   carries no family name, so `verify_family` plus per-entry family logging in
   all three install seams is now the answer, and the
   `winit_fuchsia_runtime::fonts` tests pin it. On FEMU the provider does
   honour every named family — but that is now an observation the logs make,
   not an assumption.
9. **Open follow-on:** the plan is still fixed. G3's theming work is where a
   `FontConfig`-derived plan belongs; `FontPlan` is already plain data so that
   lands without touching the fetch path. §4a records why "fetch everything"
   is not the alternative — the provider cannot be enumerated, and the cost is
   in per-face `fontdb` registration rather than in the fetch.
