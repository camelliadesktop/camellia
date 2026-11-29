# K8 — Curating the font collection

**Status: DONE — built, tested and QA'd on FEMU 2026-10-24.** Task: Epic K,
after K7 ([k7_font_library.md](k7_font_library.md)). The operator reviewed
every installed family and decided the list below.

## 1. Why the collection had families nobody chose

K4 decided to serve "everything", so `camellia_font_server` took every font
Fuchsia ships. That is two sources:
- **The platform's open-fonts collection:**
  - Roboto (with Condensed, Mono and Slab), the Droid fonts, Noto CJK and
    the Noto script fonts, Noto Color Emoji and Material Icons;
  - four Latin-only demo fonts: Alegreya Sans SC, Cutive Mono,
    Quintessential and Short Stack.
- **Prebuilt extras (K4a):**
  - Arimo, Tinos and Cousine, ChromeOS's metric-compatible stand-ins for
    Arial, Times New Roman and Courier New;
  - two older CJK fonts, NanumGothic and MotoyaLCedar.

**What removal saves.** The platform files are the same blobs as the
platform's own font package, which the image carries anyway (identical
hashes in `assembled_system.json`). So dropping them from Camellia's list
saves no disk. It shortens the picker and the boot-time index, and gives
every client fewer faces to register. Only the K4a extras are Camellia's own
bytes.

## 2. Decisions

| Family | Decision | Reason |
|---|---|---|
| Droid Sans, Droid Serif, Droid Sans Mono | **removed** | Superseded by Noto and Roboto; mostly Latin-only |
| Alegreya Sans SC, Cutive Mono, Quintessential, Short Stack | **removed** | Fuchsia demo fonts, Latin-only |
| NanumGothic, MotoyaLCedar | **removed** | Plex and Noto cover Korean and Japanese better |
| Arimo, Tinos, Cousine | kept | Latin, Greek, Cyrillic and Hebrew; documents that ask for Arial, Times New Roman or Courier New keep their layout |
| Roboto Condensed, Roboto Slab, Roboto Mono | kept | Latin, Greek, Cyrillic, in roles the operator wants available |
| Material Icons | kept | The icon font apps may name |
| Noto Sans CJK, Noto Serif CJK | kept, all 7 weights each | The operator's call; they are platform blobs, so they cost no extra disk |

**Starred defaults, in order:** IBM Plex Sans, Noto Sans, Inter Variable,
JetBrains Mono, IBM Plex Mono.

## 3. Changes

- **Build:** the six platform targets and the two extras are removed from
  `camellia_font_server/BUILD.gn`; their catalog entries and fallback-chain
  places go too.
- **Familiar names work in apps.** The catalog has aliased Arial to Arimo
  (and the other two) since K4a, but only the platform protocol used those
  aliases. Apps register families from a listing that carries file names
  only, so a client asking for "Arial" fell back to the default font.
  `camellia_fonts`'s client alias table (`COSMIC_TEXT_ALIASES`) now adds:
  - Arial -> Arimo, Times New Roman -> Tinos, Courier New -> Cousine;
  - Inter -> Inter Variable (K6c's naming caveat).
- **Previews.** Settings now picks each row's sample text in this order:
  1. the catalog's `preview` for the family, if it has one (new field,
     carried as `FamilyGroup.sample`): Noto Color Emoji shows emoji, and
     Material Icons shows icon words (home, search, settings, ...);
  2. the Latin sample, if the family covers Latin;
  3. otherwise, a word in the family's first script. That covers a
     user-installed non-Latin font too.
- **Shaping.** Every preview uses **advanced shaping**. iced's `text` widget
  defaults to basic shaping, which skips ligatures, so Material Icons first
  drew a blank row. Script samples such as Arabic need real shaping too.

## 4. Verification

- **Tests** (`fx test //src/camellia`, 28/28):
  - the integration test asserts the nine removals are gone, and that the
    kept families, the new star order and the two samples are present;
  - a real client shaping "Arial", "Times New Roman", "Courier New" and
    "Inter" lands in Arimo, Tinos, Cousine and Inter Variable;
  - unit tests cover the alias table and the preview rule.
- **On FEMU:**
  - the Fonts page shows the five stars in order;
  - Material Icons previews as icons, Noto Color Emoji as emoji;
  - the removed families are absent.
- **Collection:** 254 files, 320 faces, 69 families, about 429 MB, against
  270, 336 and 78 before. The font server's cold-boot index build was 926 ms,
  against 1032 ms.
- `run_all.py` GREEN: 26/26 scenarios, no golden moved.
