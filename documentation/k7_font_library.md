# K7 — A complete default font library, presented as families

**Status: DONE — built, tested and QA'd on FEMU 2026-10-24.** §7 is the
close-out. Task: Epic K (reopened for K7), after K6
([k6_plex_identity.md](k6_plex_identity.md)).

The operator's FEMU pass on the K6 build found three things:
1. The Settings Fonts page showed **no starred fonts**.
2. The list showed **every member** of Noto Sans and IBM Plex Sans as its own
   row (Noto Naskh Arabic UI, Noto Sans Armenian, ..., IBM Plex Sans KR, ...).
3. The operator asked for **JetBrains Mono** as the default monospace, and a
   fuller library of sans, mono and serif families, chosen from a shortlist.

## 1. Goals and non-goals

**Goals**
- **K7a, the library.** Bundle the operator's choices, each complete in the
  K6b sense (every weight, each with its italic, or one variable file per
  style):
  - Sans: Source Sans 3, Fira Sans (complete), Lato, Cantarell.
  - Mono: **JetBrains Mono (the new default monospace)**, Fira Code, Source
    Code Pro, Cascadia Code.
  - Serif: IBM Plex Serif, Noto Serif, Source Serif 4, Literata.
- **K7a, starred by default:** IBM Plex Sans, JetBrains Mono, IBM Plex Mono,
  Inter and Noto Sans, and the Settings page shows them starred on a fresh
  device.
- **K7b, families as groups.** The Settings page shows one row per family,
  with its members folded in and the **scripts it supports** listed
  ("Latin · Greek · Cyrillic · Arabic · Hebrew · ... · Korean").

**Non-goals**
- Hiding icon fonts (Material Icons) from the picker.
- Per-application font choice.
- A file picker for installing fonts (Epic S).

## 2. The library (K7a)

All of these are SIL OFL 1.1, so bundling is allowed. Each keeps its licence
text beside it as `fonts/OFL-<Family>.txt` and is credited in NOTICE.

| Family | Role | Source | Form | Coverage (Regular) |
|---|---|---|---|---|
| JetBrains Mono | **default monospace** | JetBrains/JetBrainsMono v2.304 | variable, `wght` 100-800, upright + italic | Latin, Vietnamese, modern Greek; Cyrillic 96% (lacks Ѐ Ѝ ѐ ѝ) |
| Fira Code | mono | google/fonts | variable, `wght` 300-700, **no italic** | Latin, Greek, Cyrillic; Vietnamese 2% |
| Source Code Pro | mono | google/fonts | variable, `wght` 200-900, upright + italic | Latin, Greek, Cyrillic (the italic lacks Greek and Cyrillic) |
| Cascadia Code | mono | google/fonts | variable, `wght` 200-700, upright + italic | Latin, Greek, Cyrillic, Vietnamese |
| Source Sans 3 | sans | google/fonts | variable, `wght` 200-900, upright + italic | Latin, Greek, Cyrillic, Vietnamese |
| Fira Sans | sans | google/fonts | 18 static files, Thin to Black | Latin, Greek, Cyrillic, Vietnamese |
| Lato | sans | google/fonts | 18 static files, Thin to Black | Latin, Greek, Cyrillic, Vietnamese |
| Cantarell | sans | GNOME cantarell-fonts 0.303.1 | variable CFF2, `wght` 100-800, **no italic** | Latin, Greek, Cyrillic, Vietnamese |
| IBM Plex Serif | serif | IBM/plex @ibm/plex-serif 2.0.0 | 16 static files | Latin, Greek, Cyrillic |
| Noto Serif | serif | notofonts (as Noto Sans) | 18 static files | adds polytonic Greek, extended Cyrillic, IPA |
| Source Serif 4 | serif | google/fonts | variable, `wght` 200-900 + `opsz`, upright + italic | Latin, Greek, Cyrillic, Vietnamese |
| Literata | serif | google/fonts | variable, `wght` 200-900 + `opsz`, upright + italic | Latin, Greek, Cyrillic 98%, Vietnamese |

**Fira Sans** replaces the single `FiraSans-Regular.ttf` K4e moved out of
iced. That file is an older Fira release, and one family must come from one
release. The iced-only demo's default font therefore changes version. Any
golden that shows it is re-blessed with this change, alone.

**Variable fonts with a non-400 default instance.** Source Sans 3 and Source
Code Pro declare `OS/2` weight 200, and Fira Code 300. The server lists that
weight, and cosmic-text matches through the `wght` axis
(`variable_weight_match`) and sets the coordinate from the requested weight.
So 400 still renders 400. The K6c render test extends to every variable
family to prove it, including Cantarell's **CFF2** outlines, the first in
Camellia.

**Non-standard static weights.** Fira Sans and Lato declare Thin = 250 and
ExtraLight = 275 (not 100 and 200). A request for exactly 100 or 200 misses
them; nothing in the desktop asks for those weights.

**Default monospace.** `camellia_fonts::DEFAULT_MONOSPACE_FAMILY` becomes
"JetBrains Mono" (K6's mechanism: unset means Camellia's default).

**Monospace fallback.** cosmic-text has a monospace-specific stage: when the
requested family is monospaced, a missing code point goes first to the
monospaced face that covers the most of the word. So JetBrains Mono's four
missing Cyrillic letters come from a monospaced face that has them, such as
IBM Plex Mono or Noto Sans Mono. Characters no monospaced face has use the
ordinary lists (§4 of k6). That stage needs the font system built after
registration, which the K6a companion rebuild guarantees while the interface
font is IBM Plex Sans; otherwise the common list's "Noto Sans Mono" serves.

**Starred defaults.** The catalog's `starred` list becomes IBM Plex Sans,
JetBrains Mono, IBM Plex Mono, Inter Variable, Noto Sans. `default_sans`
stays first, as the index requires.

## 3. Family groups (K7b)

### 3.1 Why the server

What belongs together is a fact the files cannot state (K4a §catalog). Noto
Naskh Arabic UI is part of "Noto Sans"; Roboto Mono is **not** part of
"Roboto". A name-prefix rule gets both wrong, so the catalog states it. The
scripts a family supports **can** be measured, from the coverage the server
already computes per face (lazily, interned).

### 3.2 Catalog

A top-level `groups` list: `(name, members)`. Every family not named as a
member is its own group of one, so a user-installed font appears as itself.
The integration test requires every name to be served.

The groups:
- **IBM Plex Sans:** its 8 companions.
- **Noto Sans:** the Noto script families, CJK and symbols.
- **Noto Serif:** Noto Serif CJK.
- **Noto Sans Mono:** Noto Sans Mono CJK.

### 3.3 Protocol

`camellia.fonts.Manager` (privileged; the Settings app already holds it)
gains:

```fidl
type FamilyGroup = table {
    1: name string:128;                 // the group, = the family a choice names
    2: members vector<string:128>:64;   // name first, then the members
    3: scripts vector<string:32>:64;    // measured, in a fixed order
    4: generic fuchsia.fonts.GenericFontFamily;
    5: starred bool;                    // the catalog's default star
    6: installed bool;                  // a user-installed family
};
strict ListFamilies() -> (struct { groups vector<FamilyGroup>:256; });
```

Groups come in the server's order (starred first).

### 3.4 Scripts, measured

`scripts.rs` (pure) holds a fixed table of about 25 scripts, each with 2-3
probe code points: Latin, Greek, Cyrillic, Armenian, Georgian, Hebrew,
Arabic, Devanagari, Bengali, Gujarati, Tamil, Telugu, Kannada, Malayalam,
Sinhala, Thai, Lao, Khmer, Myanmar, Ethiopic, Chinese (Han), Japanese
(kana), Korean (Hangul), Emoji.
- A family supports a script when any of its faces covers every probe.
- A group's scripts are the union over its members, in table order.
- The result is cached in the collection and dropped with the index on
  install or remove.

The first call computes coverage for every face (about 50 ms warm, K4a);
it is made only by the Settings app.

### 3.5 Settings app

- The Fonts page lists one row per group:
  - the name, drawn in the family's own face;
  - the scripts as a caption;
  - the star.
- The choosers offer groups. Choosing a group names its family; members are
  reached through fallback (the K6a companions for Plex; cosmic-text's lists
  for Noto).
- **Starred:** the user's list when they have starred anything, else the
  catalog defaults (`FamilyGroup.starred`). The first toggle starts from
  whichever list is shown, so the defaults are kept, not dropped.
- If `ListFamilies` is unavailable, the page falls back to today's
  per-family listing.

## 4. Performance

- **Disk:** about +38 MB in total (Fira Sans and Lato statics are the bulk);
  nothing is mapped until used (K4b).
- **Per process:** about 90 more faces to register, a microsecond each.
- **Server:** `ListFamilies` walks coverage once per collection change, and
  only when Settings asks.

## 5. Security

`ListFamilies` is on the privileged `Manager` and reads only catalog facts
and coverage. Nothing new is routed.

## 6. Testing

- **Server unit tests:**
  - script detection on synthetic coverage;
  - grouping: members fold in, the rest stay singletons, order is kept.
- **Integration tests:**
  - `ListFamilies` gives IBM Plex Sans with its companions and scripts
    including Arabic, Chinese and Korean, and Noto Sans with Armenian;
  - the starred defaults are the five;
  - every variable family renders more ink at higher weights, through the
    client path;
  - Fira Sans and Lato have every listed static weight upright and italic.
- **Settings unit tests:** the effective starred list, and toggling from the
  defaults.
- **FEMU:**
  - the Fonts page on a fresh device shows the five stars, one row per
    family, with script captions;
  - the gallery's `cosmic::font::mono` line renders in JetBrains Mono;
  - `run_all.py` GREEN.

## 7. Close-out (2026-10-24)

**K7a, the library.**
- All twelve families are bundled as designed: 86 files, about 40 MB, the
  collection now 270 files, 336 faces, 78 families.
- `variable_families_render_every_weight_from_one_file` now covers nine
  variable families. Every one stays in its family at every tested weight,
  with ink rising each step, including:
  - Cantarell's **CFF2** outlines;
  - **Source Sans 3 and Source Code Pro, whose files default to weight 200**:
    weight 400 renders with 372k ink against 153k at 200, so the axis really
    is driven.
- The completeness test covers Plex Serif, Noto Serif, Fira Sans and Lato,
  at their real static weights.
- **JetBrains Mono is the default monospace.** Every client logs
  `monospace "JetBrains Mono"`, and the gallery's `cosmic::font::mono` line
  shows JetBrains Mono's dotted zero against Roboto Mono's slashed one on the
  line above.
- **Fira Sans** now comes from one release. Replacing K4e's older Regular
  moved no golden.

**K7b, families as groups.**
- **The Settings Fonts page**, on a device with no user stars, shows:
  - **Starred:** IBM Plex Sans, JetBrains Mono, IBM Plex Mono, Inter
    Variable and Noto Sans, each with its star lit;
  - IBM Plex Sans as one row covering Latin, Greek, Cyrillic, Hebrew,
    Arabic, Devanagari, Thai, Chinese, Japanese and Korean;
  - Noto Sans as one row of 25 members and 23 scripts;
  - every other family once, with its measured scripts.
- **The integration test caught a catalog mistake on its first run:** K7a's
  edit had replaced the head of the `starred` list and left K4a's old tail
  (Roboto Condensed ... Noto Color Emoji) behind it.
- **Tests:** server unit tests for `groups::plan` and `groups::scripts`, the
  `ListFamilies` integration case, and Settings unit tests for the effective
  stars and for the first toggle keeping the defaults.
- `run_all.py` GREEN: 28/28 packages, 26/26 scenarios, no golden moved.

**One cost, now large enough to schedule.** The font server's index build:

| Collection | Cold, at boot | Warm restart |
|---|---|---|
| K4a: 103 files | 311 ms | 9 ms |
| K6b: 178 files | 586 ms | 16 ms |
| K6c: 187 files | 578 ms | (not measured) |
| **K7: 270 files** | **1032 ms** | **23-33 ms** |

The warm figure grows gently with the files. The cold one is dominated by
first-touch I/O of each file's name and style tables during a busy boot,
and it does grow with the file count. K6c's reading, that it did not, was
one noisy pair of measurements, and k6 §8.4 is corrected.

The server is an eager session child that clients wait on, so this is boot
latency. The fix recorded since K6b, a persisted index in the server's
`/data` keyed by each blob's hash, would make a cold boot read one file.

**Known and accepted.**
- **Stars show by default only until the user stars anything.** The first
  toggle copies the defaults into the user's list, so later catalog changes
  to the defaults do not reach that user. That is the usual preference model.
- **Fira Sans and Lato** declare Thin and ExtraLight at 250 and 275, so an
  exact request for 100 or 200 leaves them.
- **Fira Code has no italic** (italics are sheared), and **Source Code Pro's
  italic lacks Greek and Cyrillic** (fallback serves them).
