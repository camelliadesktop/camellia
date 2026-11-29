# K2b — WM chrome font via the shared provider client

**Status: DONE — built, unit-tested, and QA'd on FEMU 2026-08-22.** §5 carries
the measured numbers, §7 the QA record, and §8 every delta from the pre-build
design (notably: cosmic-text **panics** on an empty font database, which made a
packaged Latin floor mandatory).

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic K, **K2b**. Depends on **K2**
([k2_font_provider_stack.md](k2_font_provider_stack.md)), which **landed
2026-08-22** — `//src/camellia/camellia_fonts` exists, is unit-tested, and is
QA'd on FEMU, so this task is purely the WM consumer of it. Two notes carried
over from K2's close-out (§8) that change nothing here but are worth knowing:
`FontData` is a read-only VMO *mapping*, so the WM pays no private memory for
the ~29 MB of typefaces either; and the crate deliberately links no
cosmic-text, so the WM's `cosmic-text` dep in §3.3 is the WM's own, not one
inherited from `camellia_fonts`. Direct prerequisite of **C1**
(cosmic-text titlebar text) and **B6** (WM glyph cache).

## 1. Goals & Non-Goals

**Goals**

- Give `camellia_wm` a cosmic-text `FontSystem` populated from
  `fuchsia.fonts.Provider` (same faces, same shared client as the apps), so
  C1 can render titlebar text — including CJK/emoji window titles — with the
  system's fonts and zero embedded CJK payload in the WM binary.
- Keep the WM a **raw Flatland compositor**. Explicit architecture guard
  (from ROADMAP): do *not* rewrite the WM as a libcosmic app to get text —
  the WM embeds child viewports and interposes input; iced cannot host that
  (cosmic-comp isn't a libcosmic app either). The WM links **cosmic-text
  only** (shaping + rasterization), not iced/libcosmic widgets.

**Non-Goals**

- No text *rendering* implementation — glyph rasterization into chrome tiles,
  ellipsization, RTL, and the glyph cache are **C1/B6**; this task ends at "a
  ready `FontSystem` handed to the chrome renderer". No theme-driven font
  choice (G3). No FIDL.

## 2. Architecture & Topology

```
┌──────────────────────────────────────────────────────────────────┐
│ camellia_session.cml                                             │
│   offer fuchsia.fonts.Provider (parent) ──► #elements  (exists)  │
│   offer fuchsia.fonts.Provider (parent) ──► #camellia_wm  (NEW)  │
└──────────────────────────────┬───────────────────────────────────┘
                               ▼
┌──────────────────────────────────────────────────────────────────┐
│ camellia_wm  (meta/camellia_wm.cml: NEW `use fuchsia.fonts.       │
│               Provider`, availability optional)                   │
│                                                                  │
│  startup (wm.rs create_wm, before the first chrome raster):      │
│    let faces = camellia_fonts::connect_and_fetch(               │
│                    &FontPlan::chrome()).await                    │
│    ChromeFonts::new(faces):                                      │
│      fontdb::Database + load_font_source per face,               │
│      generic families pointed at what we fetched, then           │
│      + packaged Latin floor if the provider gave nothing         │
│        (an empty fontdb PANICS in cosmic-text -- decision 2)     │
│      FontSystem::new_with_locale_and_db("en-US", db)             │
│      (no load_system_fonts, no sys-locale -- see decision 4)     │
│    ChromeFonts { font_system, swash_cache }  → a CamelliaWm      │
│    field beside chrome_surface, threaded &mut into the raster    │
│    path, single-threaded like all render state                   │
└──────────────────────────────────────────────────────────────────┘
```

**Ordering.** Fetch runs during WM bring-up alongside the existing async
setup, **before** the first `layout_tiles`/chrome raster; chrome drawn before
fonts resolve (degraded/failed fetch) simply has no titles until C1 lands —
today's chrome draws no text at all, so there is no first-paint regression
window.

**Ownership.** `FontSystem` + `SwashCache` live in a `ChromeFonts` struct
(`camellia_wm/src/chrome_fonts.rs`). It is a field on `CamelliaWm` beside
`chrome_surface`, which is where the rest of the render state lives, and is
threaded as `&mut` into the raster path — the WM message loop is
single-threaded, so no locking. This is also the seam B6's glyph cache will
wrap. `Chrome`/`ChromeTile` do not own it, because both are per-surface and
the font system is process-wide.

## 3. Design decisions

1. **Reuse `camellia_fonts`, adding only a plan.** The fetch/dedup/degradation
   logic is identical; only the plan differs — titlebars want sans + CJK +
   emoji and no monospace. Rather than have the WM hand-build a `FontPlan`
   from `FamilySpec`s (duplicating the probe code points and family names),
   `camellia_fonts` gains a second named constructor, `FontPlan::chrome()`,
   beside K2's `FontPlan::v1()`, both composed from the same private
   per-family helpers. That is the smallest change that keeps plan knowledge
   in one crate. *(Slight revision of the pre-build "unmodified".)*
2. **A packaged Latin floor is mandatory, and it ships in the *package*, not
   the binary.** *(The pre-build text said the floor "stays", which was
   inherited from K2 and inaccurate — the WM embeds no font today, because it
   draws no text at all. The first cut of this task therefore dropped the
   floor entirely, reasoning that "no faces, so C1 draws no titles" was a
   fine degradation for a capability our own session routes. **The unit test
   written to pin that contract failed**, and the reason is decisive:
   cosmic-text does not degrade on an empty database, it **panics** —
   `shape.rs`: `font_iter.next().expect("no default font found")`. A panic in
   `camellia_wm` takes down the whole desktop. The database must therefore
   never be empty, whatever the provider does.)*
   `camellia_wm` ships `Roboto-Regular.ttf` (~147 KiB) as a `resource()` at
   `/pkg/data/fonts/`, loaded **only** when the provider yields nothing. It
   costs zero binary size, blobfs dedups it against the identical blob the
   font server already serves, and it is the same family
   `FontPlan::chrome()` requests — so degraded chrome looks like healthy
   chrome for Latin titles. Apache-2.0, attributed in NOTICE.
   `ChromeFonts::has_faces()` remains the gate C1 must check, now guarding
   only the "package is malformed" case.
3. **`cosmic-text` needs a GN group, which does not exist.** *(New — the
   pre-build note "cosmic-text is already vendored (0.19, verified) and in the
   cosmic graph" is true but insufficient: it is vendored as a **transitive**
   dep, and `cargo-gnaw` only emits public `group(...)` targets for crates
   named directly in `//third_party/rust_crates/Cargo.toml`. There is no
   `//third_party/rust_crates:cosmic-text` to depend on.)* Resolved by adding
   `cosmic-text = "0.19"` to that `Cargo.toml` and re-running
   `fx update-rustc-third-party`; the regeneration added exactly the two
   expected group targets and nothing else, and blessed into
   `third_party_patches/cargo-toml.patch`. Because the version matches what
   the libcosmic graph already resolves, the WM links the **same**
   `cosmic-text-v0_19_0` build as the apps — no second copy. The rejected
   alternative was depending on `iced_graphics` for its `cosmic_text`
   re-export, which would drag `iced_core` / `iced_futures` / `image` /
   `lyon_path` into a raw Flatland compositor and break this task's
   architecture guard.
4. **Build the `FontSystem` from a hand-populated `fontdb::Database`, not
   `FontSystem::new_with_fonts`.** *(New.)* `new_with_fonts` calls
   `db.load_system_fonts()` — a scan of Linux font directories that finds
   nothing on Fuchsia, costs a pointless directory walk, and is the source of
   the `Fallback to loading from known font dir paths` WARN seen in K2's app
   logs. It also calls `sys-locale`, which warns for the same reason. Using
   `FontSystem::new_with_locale_and_db` with an explicit `"en-US"` locale and
   our own database skips both. It also lets the WM set the generic-family
   defaults to families we actually fetch: `new_with_fonts` hardcodes
   `set_sans_serif_family("Open Sans")` and `set_monospace_family("Noto Sans
   Mono")`, neither of which Fuchsia ships (the same finding K2's close-out
   recorded for libcosmic's `CosmicTk`). The WM points them at Roboto and
   Roboto Mono, so `Family::SansSerif` resolves by name rather than by luck of
   the fallback chain.
5. **BUILD.gn:** add `cosmic-text` + `camellia_fonts` to `camellia_wm` deps.
   Linking cosmic-text into the WM adds shaping/rasterization code but **no
   widget framework** — binary-size delta recorded in §5's budget.

## 4. API & Protocol design

No FIDL. Manifest deltas (both inside `//src/camellia`, no bless):

- `camellia_wm/meta/camellia_wm.cml`: `use fuchsia.fonts.Provider`
  (`availability: optional` — degraded titles beat a failed WM).
- `session/meta/camellia_session.cml`: extend the existing parent→
  `#camellia_wm` offer block with `fuchsia.fonts.Provider`.

Internal API (`camellia_wm/src/chrome_fonts.rs`):

```rust
ChromeFonts::load() -> Self                  // fetch + build; used at bring-up
ChromeFonts::new(faces: Vec<LoadedFace>) -> Self
ChromeFonts::font_system(&mut self) -> &mut cosmic_text::FontSystem
ChromeFonts::parts(&mut self) -> (&mut FontSystem, &mut SwashCache)
ChromeFonts::has_faces(&self) -> bool        // C1 MUST check: shaping an
                                             // empty db panics (decision 2)
ChromeFonts::face_count(&self) -> usize
ChromeFonts::using_floor(&self) -> bool      // diagnostics: Latin only
```

The WM logs the same per-entry family report the apps do (K2 §4 "Verifying
what came back"), so a provider substitution is visible here too:

```
camellia_wm fonts: 'sans-serif' -> [Roboto] (1 face(s))
camellia_wm fonts: 'cjk'        -> [Noto Sans CJK JP, ... , Noto Sans Mono CJK HK] (10 face(s))
camellia_wm fonts: 'emoji'      -> [Noto Color Emoji] (1 face(s))
camellia_wm fonts: 3 typeface file(s) -> 12 face(s) in the chrome font database
```

`parts()` exists because rasterizing a laid-out glyph needs the swash cache
and the font system together, and two `&mut self` calls do not borrow-check.

`camellia_fonts` gains `FontPlan::chrome()` (decision 1).

## 5. Performance Impact Assessment

Measured on FEMU (`workbench_eng.x64`, `camellia_session`), 2026-08-22.

- **Startup:** the fetch is **3–6 ms** (three `GetTypeface` round-trips and
  three `zx_vmar_map`s — K2's mapped `FontData` means no bytes are copied),
  and building the `fontdb` from the mapped files is **~5 ms**. Total ~10 ms
  inside `create_wm`, well inside the 150 ms budget shared with K2. It runs
  before the chrome surface is allocated, so it is ahead of the first raster
  as designed.
- **Faces:** 3 files become **12 faces** in the database — Roboto, Noto Color
  Emoji, and the ten faces inside `NotoSansCJK-Regular.ttc` (SC/TC/HK/JP/KR,
  proportional and mono). That is the point of registering the collection
  whole: the per-language families cosmic-text's fallback names come from one
  buffer.
- **Steady state:** zero until C1 draws text; shaping cost is then C1/B6's
  budget.
- **Memory:** WM total **private committed = 1000 KiB** with two windows open.
  The 28.8 MB of typefaces contributes **zero private bytes** — mapped from
  the same blobs the apps map, so they appear only under shared `[blobs]`.
  The `fontdb` bookkeeping for 12 faces sits inside the process's 500 KiB of
  heap. Comfortably under the "single-digit MB" the pre-build budget allowed.
- **Binary size:** `camellia_wm` grew **1,421,368 → 1,531,960 bytes
  (+108 KiB, +7.8 %)** for the whole cosmic-text shaping stack (cosmic-text,
  fontdb, swash, skrifa, harfrust, unicode tables). Small because the linker
  drops the parts the WM does not call; C1 will use more of it.
- **Package size:** +147 KiB for the floor font (`resource`, not binary), and
  blobfs dedups it against the platform's identical Roboto blob.

## 6. Security Threat Model & Sandboxing

- One added read-only platform capability to the WM sandbox; least-privilege
  preserved (`optional`, no filesystem grant, no new exposed capability —
  nothing new is offered *from* the WM). The floor font is read from the WM's
  own read-only `/pkg`, which every component already has; it grants nothing
  new.
- Window titles (user-ish data) never leave the WM; fonts flow one-way in.
  Parser surface identical to K2's assessment.

## 7. Automated testing instructions

**Unit (off-device)** — run: `fx test camellia_wm_tests camellia_fonts_tests`.
All green (2026-08-22).

1. `camellia_fonts` already covers fetch/dedup/degradation (K2); K2b adds two
   plan cases there: `FontPlan::chrome()` is sans + CJK + emoji (no
   monospace), and — the one that matters for drift —
   `chrome_and_app_plans_share_their_family_specs`, which asserts that any
   entry appearing in both plans is byte-identical. If they diverged, the WM
   and the apps would ask for different faces and stop sharing blobs.
2. New in `camellia_wm` (`--test-filter chrome_fonts`), 4 cases:
   - `no_provider_faces_falls_back_to_the_packaged_floor` — the degradation
     contract, and the test that **caught the empty-database panic** and
     forced decision 2. Asserts `using_floor()`, `has_faces()`, and that
     "Camellia" shapes to 8 real glyphs.
   - `provider_faces_suppress_the_packaged_floor` — the floor is a fallback,
     not an addition; a healthy fetch must not also load the packaged copy.
   - `a_loaded_face_is_resolvable_and_shapes_latin` — a fetched face reaches
     the database and shapes.
   - `sans_serif_resolves_to_the_family_the_plan_fetches` — pins decision 4:
     `Family::SansSerif` must resolve to Roboto **by name**, not by luck of
     the fallback chain.

   The tests read the same `/pkg/data/fonts/Roboto-Regular.ttf` the WM does
   (one non-`testonly` `resource("chrome_font")` shared by both packages), so
   they exercise the production path rather than a synthetic face.

**On-FEMU QA — run 2026-08-22, all passed.**

```bash
fx build && fx serve
ffx session launch fuchsia-pkg://fuchsia.com/camellia_session#meta/camellia_session.cm
ffx log --filter camellia_wm dump | grep -i font
```

1. **Fetch.** `camellia_fonts: fetched 3/3 typefaces (3 distinct buffer(s),
   28807 KiB) in 3 ms`, then a family line per plan entry (`'sans-serif' ->
   [Roboto]`, `'cjk' -> [Noto Sans CJK JP, ...]` — ten faces from the one
   `.ttc` — `'emoji' -> [Noto Color Emoji]`), then `camellia_wm fonts: 3
   typeface file(s) -> 12 face(s) in the chrome font database`. No
   substitution warnings. No WARN, and notably **no**
   `Fallback to loading from known font dir paths` or `failed to get system
   locale` — the two warnings the apps emit, which decision 4 avoids.
2. **No behaviour change.** WM launches, two windows added
   (`cosmic_gallery_app` + `cosmic_hello_app`), chrome strips, close buttons,
   cascade placement and cursor all as before. Chrome draws no text, which is
   correct: that is C1. The only WARNs in the log are the pre-existing
   `WatchFocused for unknown view_ref_koid` (E0), which predate this change.
3. **Memory / size.** Recorded in §5: 1000 KiB private, +108 KiB binary.
4. **Capability-absent drill.** Removed `fuchsia.fonts.Provider` from the
   session's `#camellia_wm` offer, rebuilt, relaunched. Component manager
   logs `Optional protocol ... was not available` (the `availability:
   optional` path working), then **two** WARNs — one from `camellia_fonts`
   that the provider is unusable, one from `camellia_wm fonts` saying it fell
   back — and `0 typeface file(s) -> 1 face(s) in the chrome font database
   (packaged floor)`. The WM came up, a window was added, and chrome rendered
   normally. *(The pre-build text predicted "exactly one WARN"; two is
   correct and better — the shared client reports what it saw, the WM reports
   what it did about it.)* Offer restored and re-verified.

**Acceptance (ROADMAP_WM.md K2b):** WM builds with cosmic-text +
`camellia_fonts` ✅; fetch verified in logs on FEMU ✅; degradation drill
passes ✅; `ChromeFonts` unit tests green ✅. C1 consumes `ChromeFonts` with no
further plumbing.

## 8. Close-out — deltas from the pre-build design (2026-08-22)

1. **`cosmic-text` had no GN target** (decision 3). "Already vendored" was
   true but not sufficient — `cargo-gnaw` emits public `group(...)` targets
   only for crates named directly in `//third_party/rust_crates/Cargo.toml`.
   Adding `cosmic-text = "0.19"` there and re-running
   `fx update-rustc-third-party` produced exactly two new group targets and
   no other churn; blessed into `third_party_patches/cargo-toml.patch`. This
   is K2b's only change outside `//src/camellia`.
2. **The empty-database panic reversed the floor decision** (decision 2). The
   most valuable thing this task produced is arguably the one failing test:
   cosmic-text `expect()`s a default font during shaping, so "provider
   absent" without a floor would have been a latent compositor crash waiting
   for C1 to call it. The floor now ships in the package.
3. **`FontSystem::new_with_fonts` is the wrong constructor on Fuchsia**
   (decision 4). It calls `load_system_fonts()` (a Linux directory scan that
   finds nothing) and `sys-locale` — the source of the two warnings the apps
   log at every launch. `new_with_locale_and_db` with an explicit locale and
   our own database skips both, and lets the WM point the generic families at
   Roboto / Roboto Mono instead of cosmic-text's hardcoded "Open Sans" /
   "Noto Sans Mono". That matters *here specifically*: applications resolve
   those two names against libcosmic's **embedded** copies (K2 §4a), but the
   WM links no libcosmic and embeds nothing, so without this the generic
   families would match nothing at all. The `load_system_fonts` /
   `sys-locale` half is worth porting back to the app path, but cannot be done
   from `winit_fuchsia_runtime`: apps shape through `iced_graphics`'s
   process-global `FontSystem`, built by a `OnceLock` we do not control. That
   is G3 territory.
4. **`ChromeFonts` is dead code until C1**, and carries an explicit
   `#[allow(dead_code)]` saying so. K2b's whole deliverable is a seam; the
   unit tests are what exercise it today.
5. **`FontPlan::chrome()` was added to `camellia_fonts`** (decision 1),
   making "reuse unmodified" slightly untrue but keeping all plan knowledge
   in one crate. `v1()` and `chrome()` now compose the same private
   `FamilySpec` helpers, and a test asserts the shared entries cannot drift.
6. **Open follow-on:** C1 consumes `ChromeFonts::parts()`; B6 wraps it with a
   glyph cache. Neither needs further plumbing here. The WM still has no
   locale source — `WM_LOCALE` is pinned to `"en-US"`, which only affects Han
   unification (which of Noto Sans CJK's per-language faces a CJK title
   shapes with). Wiring `fuchsia.intl.PropertyProvider` is a G-series concern,
   not C1's.

---

# 9. Follow-up: the plan never asked for a bold face (2026-08-26)

Found while making SSD titles match CSD ones visually. C1 shapes titlebar text
with `Weight::BOLD`, matching libcosmic's `widget::text::heading`. It had been
rendering **regular** since C1 landed, and nobody noticed because a
weight fallback is silent by construction.

## 9.1 The chain

`fuchsia.fonts/TypefaceRequest` carries a `TypefaceQuery.style: Style2 {slant,
weight, width}`, and `GetTypeface` answers **one face per request**. K2's
`FamilySpec` never populated `style`, so every request defaulted to
`WEIGHT_NORMAL` and the plan came home with regular faces only. The WM then
registered those in `fontdb` and asked cosmic-text for bold.

Neither cosmic-text nor swash **synthesises** a bold (no faux-bold stroke
dilation). A `Weight::BOLD` query against a regular-only database matches the
nearest available weight and shapes happily. No warning, no error, no counter —
just thinner text than the toolkit next to it.

## 9.2 The fix

`FamilySpec` grows `weight: Option<u16>`, wired into `to_request()` as
`Style2 { weight, .. }`, and a `sans_bold()` entry (Roboto @ 700) joins **both**
`FontPlan::chrome()` and `FontPlan::v1()` — both, so the two paths keep sharing
blobs by `buffer_id` rather than each fetching its own copy.

The WM's packaged floor needed the same treatment: `chrome_font` in
`camellia_wm/BUILD.gn` now ships `Roboto-Bold.ttf` beside `Roboto-Regular.ttf`.
Otherwise the no-provider degraded path would lose the weight the provider path
has, which is a worse bug than the original — it only appears when something
else is already wrong.

On FEMU: `camellia_wm fonts: 4 typeface file(s) -> 13 face(s)` (was 3 -> 12),
zero extra private bytes (K2 maps, never copies), and the same title measured
before and after went from single-pixel stems to two-pixel stems at identical
positions.

## 9.3 The general lesson

**A font stack degrades silently in every axis.** A missing family falls back, a
missing weight falls back, a missing code point falls back — and each of those
is *correct* behaviour for a text renderer facing an incomplete database. So the
absence of a warning proves nothing, and the test that would have caught this is
not a unit test but a measurement of ink.

## 9.4 A pinned non-invariance

Adding the bold face broke
`title_text::placement_is_translation_invariant_for_integral_offsets`, which had
asserted that shaping a line at `x` and at `x + n` produces glyph keys differing
only by translation. That is **not true** of `glyph.physical()`: the key carries
a subpixel bin (`x_bin`/`y_bin`), and a glyph whose accumulated advance lands on
a bin boundary flips bins under any rounding. The regular face happened not to
have one at the tested offsets; the bold face's different advances do.

Production is unaffected precisely because of B6's design: `raster_title` blits
a key **baked at origin `(0, 0)`** and adds an integer origin afterwards, so the
bin is fixed at bake time and never re-derived. The test now asserts what is
actually true (integer positions translate; baking is deterministic), and a
second test — `subpixel_bin_is_not_translation_invariant_which_is_why_b6_bakes_it`
— asserts the non-invariance on purpose, so the next person to assume otherwise
reads the reason instead of rediscovering it.
