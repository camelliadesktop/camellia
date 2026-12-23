# K6 — IBM Plex as Camellia's type identity

**Status: built and QA'd on FEMU 2026-10-24.** §6 is the close-out; §7
records the weight and italic decisions (K6b), and §8 the same for the
alternatives Inter and Noto Sans (K6c), both the same day. Task:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic K, **K6** (the default UI font), with
**K6a** (companion fallback) as the mechanism it needed. Follows K5 (smooth
text).

## 1. The decision

The shortlist from K4 was Inter, IBM Plex Sans and Noto Sans. The operator
saw all three on the smooth (K5) renderer, in the same scene with Greek,
Cyrillic and accented Latin, and chose **IBM Plex Sans**, with **IBM Plex
Mono** to match. All three, plus Plex Mono, are bundled and starred.

### 1.1 Script coverage

Measured from each Regular file's `cmap`. Percentages are of the assigned
code points in each range; U+03A2, which Unicode leaves unassigned, is
excluded from Greek.

| Range | IBM Plex Sans | IBM Plex Mono | Noto Sans | Inter |
|---|---|---|---|---|
| Latin: Western/Central European (U+00C0-017F) | 100% | 100% | 100% | 99% |
| Latin: Vietnamese (U+1EA0-1EF9) | 100% | 100% | 100% | 100% |
| **Modern (monotonic) Greek** (U+0391-03CE) | **100%** | **2%** | 100% | 100% |
| Polytonic Greek (U+1F00-1FFE) | 0% | 0% | 91% | 91% |
| **Cyrillic** (U+0400-045F: Russian, Ukrainian, Belarusian, Bulgarian, Serbian, Macedonian) | **100%** | **100%** | 100% | 100% |
| Extended Cyrillic (U+0460-04FF: Kazakh, Uzbek, ...) | 60% | 60% | 100% | 95% |
| IPA (U+0250-02AF) | 1% | 1% | 100% | 94% |
| Arabic, Hebrew, Indic, Thai, CJK, Hangul | 0% | 0% | 0% | 0% |

So **modern Greek and standard Cyrillic are part of IBM Plex Sans itself**,
and render in Plex with no fallback. **IBM Plex Mono covers standard
Cyrillic but not Greek**, so Greek in monospace text comes from another
font through the fallback lists.

None of the four covers the non-Latin scripts in the last row; they always
came from Noto through fallback. What Plex has, and the others do not, is a
**superfamily**: IBM publishes Plex Sans Arabic, Hebrew, Devanagari and
Thai, and Plex Sans JP, KR, SC and TC, all drawn to match. The operator
asked for those to be used, so that text in those scripts looks like Plex
too.

### 1.2 Which font renders each script (interface font IBM Plex Sans)

| Script | Rendered by |
|---|---|
| Latin (including Vietnamese), modern Greek, standard Cyrillic | **IBM Plex Sans** |
| Arabic, Hebrew, Devanagari, Thai | **IBM Plex Sans Arabic / Hebrew / Devanagari / Thai** (companions, §4) |
| Chinese (Simplified, Traditional, Hong Kong), Japanese, Korean | **IBM Plex Sans SC / TC / JP / KR** (companions, §4); Hong Kong uses TC; code points a companion lacks (e.g. Korean Hanja) fall to Noto Sans CJK |
| Polytonic Greek, the missing extended Cyrillic letters, IPA | Noto Sans |
| Emoji | Noto Color Emoji |
| Armenian, Georgian, Bengali and the other Indic scripts (Gurmukhi and Ol Chiki since N5), Ethiopic, Lao, Khmer, Myanmar, Sinhala | the matching Noto family |

IBM publishes **no** Plex for anything in the last three rows. Noto is the
right fallback for them anyway.

## 2. Goals and non-goals

**Goals**
- When the interface font is IBM Plex Sans, every script Plex designs for
  renders in Plex's design, in the WM's titles and in every libcosmic app.
- Every other script, and every code point a companion lacks, still renders,
  from Noto, exactly as before.
- Choosing a different interface font restores the previous behaviour
  exactly. Naming a Noto family explicitly still gets Noto.
- Plex Sans and Plex Mono become the defaults (unset settings mean Plex).

**Non-goals**
- Synthesising a Plex look for scripts IBM did not design.
- Changing the font server's own code-point fallback (the platform
  `GetTypeface` path). Camellia's clients do not use it for text; leaving it
  alone keeps this change invisible to anything else.

## 3. Why fallback, and how cosmic-text does it

cosmic-text chooses a face for a run in three stages
(`font/fallback/mod.rs`, `FontFallbackIter::next_item`):

1. **The requested family**, one face only (the best weight match).
2. **The script's fallback list**: for each script, family **names** from the
   platform's `Fallback` impl (`unix.rs`): Arabic -> "Noto Sans Arabic",
   Han -> "Noto Sans CJK SC/JP/KR/TC/HK" by locale, Hangul -> KR, kana -> JP.
3. The common list ("Noto Sans", ..., "Noto Color Emoji"), then any face.

Stage 1 yields one face, so making the companions members of the "IBM Plex
Sans" family would not work. Renaming companions to the Noto names would make
two faces claim one name, decided by the order of an internal sort, and break
explicit requests for Noto.

Stage 2 is the right lever, and cosmic-text exposes it: a `FontSystem` can be
built with any `Fallback` (`new_with_locale_and_db_and_fallback`). The one
catch is that it reads the fallback only **at construction**: its `Fallbacks`
caches per-script lists the first time it meets a script.

## 4. Design (K6a)

- **`camellia_fonts::companions`** (pure, shared by the WM and both runtimes):
  - `COMPANIONS`: per interface family, the pairs (name cosmic-text asks for,
    companion). Today one family: IBM Plex Sans -> 8 companion families, with
    Plex Sans TC also standing for Hong Kong.
  - `CompanionFallback::for_interface(family)`: cosmic-text's own
    `PlatformFallback`, with each companion **inserted in front of** the name
    it stands for, e.g. Arabic -> ["IBM Plex Sans Arabic", "Noto Sans
    Arabic"]. The Noto name stays behind it, so Korean Hanja (absent from
    Plex Sans KR) still reaches Noto. Every other list is the platform's,
    unchanged.
  - `companions_of(family)`: the table entry, used to decide whether anything
    changes.
- **Applying it means rebuilding the font system** around the same database
  and locale: no face is re-registered, re-read or re-mapped, and font ids
  are unchanged.
  - **Apps:** the iced fork's `FontSystem::set_fallback` (one function; it
    also bumps the version so laid-out text re-shapes). The runtime's
    `theme::apply_companions` calls it from each settings snapshot, **only
    when the companion set changes**. Switching between two families that
    have no companions is not a change, so nothing is rebuilt and nothing
    moves.
  - **WM:** `ChromeFonts::set_ui_family` does the same to its own system; the
    `on_style_changed` that always follows re-rasters the titles.
- **Collection** (`camellia_font_server`, all OFL 1.1, one shared licence
  text, `fonts/OFL-IBMPlex.txt`):
  - Plex Sans 1.1.0 and Plex Mono 2.5.0, starred: seven weights each at
    first, **completed to all sixteen files each by K6b** (§7).
  - Plex Sans Arabic, Hebrew, Devanagari, Thai 1.1.0: Regular, Medium,
    SemiBold, Bold, **plus Light from K6b** (IBM ships no italics for them).
  - Plex Sans JP 3.0.0, KR 1.1.0, SC 1.1.0, TC 1.1.1: Regular and Bold only,
    as **unhinted CFF OpenType**, the smallest form IBM ships (JP: 4.0 MB per
    weight as OTF against 5.4 MB as TTF). Two weights, because headings are
    the only non-regular text and cosmic-text picks the nearest weight.
  - All in the catalog with `fallback: false`, so the server's own fallback
    order is unchanged. The integration test now also checks that every
    family in `COMPANIONS` is served.
- **Dependency:** `unicode-script` promoted to a direct dependency (the
  `Fallback` trait names `unicode_script::Script`). It was already vendored at
  0.5.8; `fx update-rustc-third-party` produced exactly the `lilt` result, two
  `group` stanzas and one `Cargo.lock` line.

## 5. Making Plex the default (K6)

"Unset" in `camellia.settings.Fonts` has always meant "each toolkit's
default" (K4c): Roboto in the WM, Open Sans in libcosmic. K6 changes what
unset **means** rather than writing a value into the settings:
`camellia_fonts::DEFAULT_INTERFACE_FAMILY = "IBM Plex Sans"` and
`DEFAULT_MONOSPACE_FAMILY = "IBM Plex Mono"`, read by the WM and the runtime.
So a device whose stored settings already say "default" gets Plex too, and
`settings-ctl theme fonts interface default` keeps meaning "Camellia's
default". The catalog's `default_sans` (what an empty platform query answers)
becomes IBM Plex Sans, first in the starred list.

Not changed: `iced_fuchsia`'s own default font (Fira Sans, explicit in its
`program.rs`) for the iced-only demo, and the WM's packaged Roboto floor,
which exists only for a session without a font server.

## 6. Close-out (2026-10-24)

**Size.** The Plex additions are 38 MB of the collection: CJK 33 MB (SC
13.8, TC 9.2, JP 8.1, KR 1.9), the four script families 3.1 MB, Plex Mono
1.2 MB, Plex Sans 1.4 MB. Stored once, mapped lazily (K4b): a family costs
nothing in any process until text uses it.

**Companions (commit 1: mechanism and fonts, default unchanged).**
- 3 new pure unit tests in `camellia_fonts`: the Plex lists for every
  covered script and locale; platform lists unchanged for other scripts and
  other families; every replaced name is one the platform actually asks for,
  so a cosmic-text rename fails a test instead of silently disabling a
  companion.
- On FEMU, a notification mixing Arabic, Hebrew, Devanagari, Thai,
  Simplified and Traditional Chinese, Japanese, Korean, polytonic Greek,
  Cyrillic and emoji, captured under Noto Sans and under IBM Plex Sans: every
  Plex-designed script changes design; polytonic Greek and emoji stay Noto.
  Every client logged the switch (`K6a: 9 companion fonts for "IBM Plex
  Sans"`) and back (`0 ... for "Open Sans"`).
- `run_all.py` GREEN with no golden moved: the mechanism is invisible until
  the interface font has companions.

**Default (commit 2).**
- From boot, the WM and every client log `9 companion fonts for "IBM Plex
  Sans"` with no font setting touched. A capture of the gallery and the
  multi-script notification shows Plex in the WM title, the panel, the dock,
  the app and every Plex-designed script.
- The WM keeps Roboto when its database has no Plex (the K2 plan path and the
  packaged floor), via `default_ui_family`; its unit test pins that.
- B8: exactly the 8 text crops K5 moved changed again, and were re-blessed
  alone: floating_ssd, focus_pair, toast, launcher x2, dock_label,
  dock_menu, rapid_keys. Every other crop is bit-exact.
- `run_all.py` GREEN: 28/28 packages, 26/26 scenarios.

**Known and accepted.**
- **Scripts IBM did not draw stay Noto:** polytonic Greek, emoji,
  Armenian, Georgian, Bengali and the other Indic scripts, Ethiopic, Lao,
  Khmer, Myanmar, Sinhala. That is the correct fallback, not a gap to fill.
- **CJK is Regular and Bold only.** Medium and SemiBold text in CJK takes
  the nearer of the two.
- **The degraded paths are not Plex.** That covers the iced-only demo's Fira
  Sans default and the WM's packaged Roboto floor, which exists only for a
  session without a font server.

## 7. Weights and italics (K6b, 2026-10-24)

The operator asked whether more weights were worth bundling, and how italics
work. The answer depends on two properties of cosmic-text's face matching,
verified in its source (cosmic-text 0.19.0) rather than assumed.

### 7.1 How a face is chosen

1. **The requested family is used only at an exact weight.**
   `FontFallbackIter::default_font_match_key` keeps a key only when
   `font_weight_diff == 0` (or the face is variable and its `wght` axis covers
   the weight). If the interface family lacks the weight asked for, its
   whole run falls through to the script and common fallback lists, i.e. to
   **another family**. It does not use the nearest weight. K4d already showed
   this with a real font: Lobster ships one weight, and bold headings
   rendered in a fallback face.
2. **A missing italic is faked.** `FontMatchKey` sorts by weight difference
   before style difference, so at an exact weight the upright face wins over
   an italic face of a nearby weight. `shape.rs::override_fake_italic` then
   sets `CacheKeyFlags::FAKE_ITALIC`, and swash shears the upright outline. A
   real italic is a separate design (Plex's has its own letterforms), so a
   faked one is a visibly different thing.
3. **Fallback faces take the nearest weight.** Stages 2 and 3 walk the match
   keys in weight-difference order with no exactness filter. So a companion
   (§4) or a Noto face lacking the requested weight still serves it, from its
   nearest weight. That is fine for scripts that are not the interface
   family.

### 7.2 What this meant for the seven-weight bundle

- The desktop was covered. libcosmic asks for 300, 400, 600 and 700
  (`font::light`, `default`, `semibold`, `bold`), all bundled, and never for
  italics.
- An application or a user asking for Thin (100), ExtraLight (200) or Text
  (450) would have dropped out of Plex entirely.
- Italics at Light, Medium and SemiBold were sheared uprights, not Plex's
  italic. An editor is where this shows: syntax themes commonly set comments
  in italic, in the monospace family.

### 7.3 Decisions

| Family | Decision | Why | Cost |
|---|---|---|---|
| Plex Sans | **Complete: all 16 files** (Thin, ExtraLight, Light, Regular, Text, Medium, SemiBold, Bold, each upright and italic) | It is the interface family, the one that needs exact weights, and every weight then has its real italic | +1.8 MB (3.2 MB total) |
| Plex Mono | **Complete: all 16 files** | Same reasoning; italics matter most in code | +1.6 MB (2.8 MB total) |
| Plex Sans Arabic, Hebrew, Devanagari, Thai | **Add Light** (now Light to Bold) | Light is a weight libcosmic asks for; the other weights were already there. Thin, ExtraLight and Text are not added: nearest-weight fallback serves them acceptably, and nothing asks for them | +0.8 MB |
| Plex Sans JP, KR, SC, TC | **Unchanged: Regular and Bold** | Nearest-weight fallback serves Light and SemiBold. Each extra weight costs 1-7 MB per region | none |
| Plex Sans Variable | **Not used** | IBM's variable Plex Sans is a 0.2.0 pre-release. cosmic-text does honour a `wght` axis, but static files are the proven path through K4b's lazy registration | none |
| Italics for the script families | **None exist** | IBM ships no italic Plex for Arabic, Hebrew, Devanagari, Thai or CJK; these scripts have no italic tradition. A requested italic is sheared by cosmic-text, as upstream does everywhere | none |

**Bloat.** The 22 added files are 4.2 MB on disk, bringing the Plex
additions to 42 MB of the collection's ~390 MB. They cost no memory until
text uses them (one shared VMO per file, mapped lazily, K4b). Two costs do
scale with the number of **faces** rather than bytes, both small:
- every client registers every face at start-up, about a microsecond each;
- cosmic-text opens each weight-mismatched face once per distinct text style
  to check for a `wght` axis (K4b's gotcha).

Going from 222 to 244 faces moves neither measurably.

**One cost that is measurable: the font server's cold boot.** Its index
build reads each file's names and styles. Measured on FEMU:

| | K4a (103 files) | Now (178 files) |
|---|---|---|
| Cold, at boot | 311 ms | 586 ms |
| Warm restart | 9 ms | 16 ms |

The cold figure grows with the number of files competing for disk at boot.
The warm figure shows that the parsing itself is cheap. The server is an
eager session child and clients wait for its first answer, so this is on the
boot path.
- On FEMU it is hidden in a boot that takes far longer.
- On the NUC it is H0's to measure.
- If it matters, the fix is to persist the index in the server's `/data`,
  keyed by each file's blob hash, so a cold boot reads one file instead of
  178. That is not done here.

**Test.** `plex_sans_and_mono_have_every_weight_upright_and_italic`
(integration) requests each family at 100, 200, 300, 400, 450, 500, 600 and
700, upright and italic, and requires a face of exactly that weight and
slant. A missing file fails it, rather than silently degrading into
§7.1's fallbacks.

## 8. Inter and Noto Sans in full (K6c, 2026-10-24)

§7's rules apply to every family a user can choose, not only the default.
Inter and Noto Sans are the two alternatives offered in the picker, and Noto
Sans is also cosmic-text's common fallback for Latin, Greek and Cyrillic.
Each was incomplete:
- **Noto Sans:** four files (K4a), with no Light or SemiBold. Chosen as the
  interface font, libcosmic's light labels and semibold headings would have
  left the family.
- **Inter:** seven files. Its Light, Medium and SemiBold italics were sheared
  uprights.

### 8.1 Decisions

| Family | Decision | Why |
|---|---|---|
| Inter | **The two variable files** (`InterVariable.ttf`, `InterVariable-Italic.ttf`) **replace the seven static ones** | Axes read from `fvar`: `wght` 100-900 and `opsz` 14-32, no width axis. Two files, 1.7 MB, cover every weight with its real italic, smaller than the 2.9 MB they replace |
| Noto Sans | **Complete, static: all 18 files**, Thin to Black, each upright and italic | Same source as K4a (notofonts.github.io, unhinted TTF). The four files already shipped are byte-identical to that release, so nothing existing changes. Static rather than variable because these are the proven path, and Noto's variable packaging was not assessed |

### 8.2 How a variable font works here

cosmic-text 0.19 handles a variable `wght` axis end to end:
- **Matching:** `FontMatchKey::variable_weight_match` accepts a face whose
  axis covers the requested weight, so §7.1's exact-weight rule is met by
  the one file.
- **Shaping and rasterizing:** `swash.rs` sets the `wght` coordinate from
  the glyph's weight.

Nothing in Camellia changed for it. The server lists the file as one face
at its `OS/2` weight (400), clients register it lazily like any other, and
it maps on first use.

**Measured** through the production client path (the integration test
`inter_variable_renders_every_weight_from_one_file`): "Hamburgefonstiv" at
32 px stays in "Inter Variable" at every weight. Its ink grows with weight:

| Weight | Ink |
|---|---|
| 200 | 248,638 |
| 400 | 469,985 |
| 600 | 634,842 |
| 900 | 906,207 |

On FEMU, choosing it as the interface font gives a bold title bar and
regular body text, both from the one file.

### 8.3 Known and accepted

- **The name is "Inter Variable".** rsms names the variable build that
  deliberately, so it can be installed beside the static one. The server
  reads names from files, so that is what the picker shows. The catalog
  aliases "Inter" to it for the platform protocol, but clients match by the
  file's name.
- **The picker would list one face (Regular) per variable file**, because
  the server records one weight per file. Text renders every weight
  regardless. If more families go variable, the fix is for the server to
  list a variable font's named instances.
- **Optical size is not driven.** cosmic-text sets only `wght`, so `opsz`
  stays at 14 (the text design) at every size, and large headings do not get
  Inter Display. That is a refinement, not a regression.
- **Never mix a family's static and variable files.** Two faces at one
  weight make matching order-dependent. Inter's static files are removed,
  not kept beside the variable ones.

### 8.4 Costs

- **Disk:** Noto Sans +14 files (7.6 MB for all 18); Inter -1.2 MB. The
  collection is now 187 files, 253 faces.
- **Cold boot:** the font server's index build is 578 ms, against 586 ms with
  178 files. *Corrected by K7 (k7_font_library.md §7): with 270 files it is
  1032 ms, so the cold figure does grow with the file count; this pair was
  within boot noise.*
- **Pixels:** the default (Plex) desktop is unchanged. `run_all.py` is
  GREEN (28/28 packages, 26/26 scenarios) with no golden touched.
