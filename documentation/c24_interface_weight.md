# C24 — IBM Plex Sans Medium as the interface weight

**Status: DONE — built, tested and accepted on FEMU by the operator
2026-10-29.** Superseded by [K11](k11_stem_darkening.md): the default is Regular
again, and the button change and the weight picker are gone. Epic C backlog ([ROADMAP_WM.md](../ROADMAP_WM.md)).

## 1. Goal and decisions (operator, 2026-10-29)

- A slightly heavier interface: IBM Plex Sans **Medium** (500) is the
  default weight instead of Regular (400). It was chosen from a live FEMU
  A/B: the same gallery screen at 400 and 500, switched with `settings-ctl`.
- The user can **choose the weight** in Settings.
- The WM's SSD titles stay Bold (700).

## 2. What the A/B found

K4c's `FontChoice.weight` already reached every libcosmic client, so the
switch was live. Titles, labels and the panel clock got heavier, but
**button labels did not**:
- every libcosmic button builder (text, icon, link, image) sets
  `font_weight: Weight::Normal`;
- it then builds the label font as `Font { weight, ..font::default() }`,
  which keeps the interface family and forces 400.

## 3. Design

- **Default.** `camellia_fonts::DEFAULT_INTERFACE_WEIGHT = 500`, beside K6's
  `DEFAULT_INTERFACE_FAMILY`. `winit_fuchsia_runtime::theme::apply_fonts`
  uses it for an unset `Fonts.interface`. The first theme snapshot is applied
  before `bootstrap()` returns, so iced's default font (text inputs) is
  Medium too. The provider's store is unchanged: unset still means "Camellia's
  default".
- **Fork edit** (libcosmic, blessed):
  - `font::regular_weight()` returns the interface font's weight on Fuchsia
    and upstream's `Normal` elsewhere;
  - the button builders use it in place of `Weight::Normal`;
  - `extra_large`'s deliberate `Light` is kept;
  - `semibold()` and `bold()` stay absolute (600 and 700).
- **Weights from the server.** cosmic-text uses a family only at an exact
  weight, so a picker may offer only weights the family has.
  - `camellia.fonts.FamilyGroup` gains `8: weights`: the upright weights of
    the group's head family, ascending and distinct (at most 16). This is an
    additive table field.
  - The face-listing fallback derives the same weights from `ListedFace`.
- **Settings, Fonts page:**
  - a **Weight** dropdown under the interface and the monospace font, naming
    the weights the family in effect has, defaults included;
  - choosing one writes `FontChoice { family, weight }`;
  - a family change keeps the weight in effect if the new family has it,
    else Regular, else the nearest (`fonts::pick_weight`).

## 4. Close-out (2026-10-29)

**Evidence:**
- Unit tests:
  - `winit_fuchsia_runtime_tests`: unset fonts give Plex Sans Medium, and
    `font::regular_weight()` (the buttons) follows it while `semibold()`
    stays 600;
  - `camellia_settings_app_tests`: `pick_weight` and `weight_name`;
  - the font server tests pass.
- The fork patch was regenerated and `sync-submodules.sh --verify-only` is
  OK for all four patched forks.
- FEMU: the operator checked the default, the button labels and the weight
  picker, and accepted them.

**Not part of this change:** the operator's `defaults.ron` edits (title bar
43, grab margin 7) are C19's. Until C19 lands them with their test and lint
updates, the WM's scaled-config test and C10's `G-bar` rule fail against
them.
