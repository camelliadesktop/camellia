# C11 — Retune camellia-dark / camellia-light

**Status: DONE — built, tested and QA'd on FEMU 2026-10-25 (§5).** Epic C, phase A, after C10, C13 and C14.

## 1. Direction (operator, 2026-10-25)

macOS's simple aesthetic on COSMIC's machinery:

- Untinted surfaces; the app windows were too strongly hinted.
- A thin accent edge on the active window.
- A green accent taken from the default wallpaper.
- Fully rounded controls; large soft shadows.

Every value below was chosen by the operator from measured options.

| | camellia-dark | camellia-light |
|---|---|---|
| Default wallpaper | **Curvy dark** (`curvy-dark`, curvaturingster) | **Curvy light** |
| Window background (`bg_color`) | `#1E1E1E` (macOS) | `#ECECEC` (macOS) |
| Containers (`primary_container_bg`) | `#262626` | `#FFFFFF` |
| Tint | none (neutral palette, no `neutral_tint` / `text_tint`) | none |
| Accent | `#4FBF97`, Curvy's pastel green (7.3:1 on the window) | `#08906C`, Curvy's bold green (3.4:1: ring and glyphs; cosmic-theme derives a darker shade for accent *text*, its own < 4:1 rule) |
| Active window | 1 px accent ring | 1 px accent ring |
| Inactive window | 1 px hairline in the theme's divider grey | the same |
| Unfocused title text | its own grey, 3:1 floor (libcosmic's 50% rule) | the same |
| Corners | controls pill (`radius_xl` 160), windows 10 (`radius_s` 6 + 4), popups 10 (`radius_m`) | the same |
| Shadow | 32 px, 8 px down, 0.50 focused / 0.30 unfocused | 32 px, 8 down, 0.28 / 0.16 |
| Desktop (fallback colour) | `#161616`, neutral (was the teal-tinted slate) | `#c8c6c3` |
| Header, gaps, spacing | libcosmic defaults (Standard header, gaps 0/8) | the same |

**Out of scope:**
- **Translucent popups, menus, notifications and the launcher** (92% opaque)
  are a task of their own, **C17**, after this one. They need the shadow's
  solid corner cells (C3) opened up, and libcosmic's frosted path verified on
  Fuchsia.
- **The other bundled themes** keep their values, but are re-measured.

## 2. Facts that shape the design (verified)

1. **libcosmic draws its own 1 px window border on Fuchsia.** Both
   `Application::view_main` (`app/mod.rs`, `padding(1)` and a `bg_divider`
   border when not maximized) and the Fuchsia secondary-window wrapper
   (`app/cosmic.rs`, C9) do it. Fuchsia never sets `Core::window.is_maximized`
   (C9), so it is always the bordered branch.
2. So a CSD header is **1 + 47 = 48 px** from the client's edge, and the
   close button is **1 + 7 = 8 px** in. C10's model of 47 / 7 normally and
   48 / 8 when maximized was wrong on both counts. The real SSD/CSD gap is
   1 px in every state.
3. With a 1 px WM ring, CSD windows would show **two** edges: the ring, and
   libcosmic's divider just inside it.
4. The WM's control spacing is configuration (`control_spacing` 8) while
   libcosmic's is the theme's `space_xxs` (Newspaper 4): C10's ratchet.
5. `ring_muted` is today both the inactive ring *and* the unfocused title and
   glyph colour (C4's "one grey"). A hairline faint enough to look like
   macOS's would fail the 3:1 title floor.

## 3. Design

**Themes.** The two `.ron` builders carry the values above.
`Extension::default` gains per-mode shadows and the neutral dark desktop. A
pre-C13 store's old default slate still reads as "never chosen" and now maps
to `#161616`.

**One owner of the window edge.** A fork edit, `cfg(target_os = "fuchsia")`,
removes libcosmic's own window border and its 1 px padding from both sites.
The WM's ring (accent when active, hairline when not) becomes the only edge
on every window, SSD or CSD. CSD headers become 47 px with the close button
7 px in from the gutter, exactly the SSD metrics, so parity holds by
construction. The edit is blessed per `third_party_patches/README.md`: live
fork, rsync, patch regenerated, `sync-submodules.sh --verify-only`.

**Chrome table.** Two fields are added to the FIDL table (flexible, so old
readers ignore them):

| Field | Source | WM use |
|---|---|---|
| `unfocused_text` | libcosmic's 50% rule | unfocused title text and glyphs (was `ring_muted`) |
| `control_spacing` | the theme's `space_xxs` | overlays the configuration's `control_spacing`, so SSD controls follow the theme (Newspaper) |

`ring_muted` becomes the theme's divider colour (`bg_divider`): the inactive
hairline. A WM with no provider falls back to its own `unfocused_color`.

**Packaged defaults (operator-approved)**, in `defaults.ron` and the WM's
serde mirrors:
- wallpapers: `curvy-dark` and `curvy-light`;
- the `theme:` fallback set to the new camellia-dark: ring and
  `floating_border` 1, corner 10, chip radius 160, popup 10, plus every
  colour C10's lint compares.

**C10's lint** corrects its libcosmic model: border 0 after the fork edit,
and no maximized branch on Fuchsia. It checks `unfocused_text` for the title
floor and uses `control_spacing` from the theme. The ratchet then loses
G-bar, G-controls-maximized, Newspaper's G-controls, F-metric and
camellia-light's C-ring-header. What remains is re-measured, and either fixed
or recorded as deliberate.

## 4. Tests and QA

- **`camellia_settings_tests`:** the lint, with the spec sheet regenerated;
  the theme defaults; the extension migration.
- **`camellia_wm_tests`:** the overlay of the new fields; packaged-config
  agreement.
- **Goldens:** B8 pins cosmic-dark, whose unfocused *ring* becomes the
  divider grey. Crops showing an unfocused ring change on purpose and are
  re-blessed with the diff inspected first. Nothing else may move.
- **FEMU operator pass:** both modes over Curvy and two other wallpapers.
  SSD and CSD windows side by side within 1 px on bar height, control pitch
  and glyphs at 1.0 and 1.35. The 1 px ring and hairline read at both
  scales.
- `run_all.py` green.

## 5. Close-out (2026-10-25)

**Built as designed:**
- **Themes and defaults:** the two theme builders; per-mode shadows and
  the neutral dark desktop (`Extension::default`); the Curvy defaults; the
  WM's fallback block and its serde mirrors (C10's lint now finds no
  fallback mismatch at all).
- **Chrome table:** gains `unfocused_text` and `control_spacing`;
  `ring_muted` is the divider hairline.
- **The fork edit:** blessed, the patch regenerated (only the two hunks
  moved), and `sync-submodules.sh --verify-only` byte-identical.
- **WM pitch rounding:** the control gap is now the rounded pitch less the
  rounded button. C10 measured Newspaper's controls 1.85 px off at 1.35
  even after the theme's spacing reached the WM, because three separate
  roundings accumulate. The fix makes the third button's edge within
  0.5 px of exact; a new test pins it.
- **C10's model corrected** (border 0, no maximized branch on Fuchsia).

**The ratchet:** down to five entries, all deliberate:
- the four light themes' rings against the fallback grey desktop. No
  mid-tone ring reaches 3:1 against both a near-white header and a grey
  desktop, and the desktop sits under the default wallpaper;
- cosmic-light's upstream unfocused title.

Cleared: G-bar, G-controls-maximized, Newspaper's G-controls, F-metric,
camellia-light's C-ring-header and lyan-light's C-ring-delta.

**Measured against macOS** (C10 §9.3): window and container surfaces
match exactly in both modes. Text derives as `#eeeeee` / `#202020` against
macOS's 85% `#dddddd` / `#232323`, because cosmic-theme picks text by its
own contrast rule rather than by alpha.

**Goldens:** three crops changed on purpose, and each diff was inspected
before re-blessing:
- `floating_csd/corner_top_left`: libcosmic's own border is gone from the
  arc;
- `floating_csd/header`: the CSD controls moved 1 px up and right, onto the
  SSD positions;
- `focus_pair/unfocused_titlebar`: the inactive hairline is the divider
  grey; the title text is unchanged.

`--update` also rewrote two crops that had passed (`focused_ring`,
`shadow_overlap`). They were restored, and still pass against their
originals three runs in a row.

**FEMU operator pass, packaged defaults:**
- Curvy dark and light.
- The gallery (CSD) behind hello (SSD).
- No pink anywhere.
- The focused window: one 1 px green ring on a 10 px corner.
- The unfocused CSD window: a 1 px grey hairline and grey controls.
- Pill buttons, macOS surfaces, in both modes.
- Operator mode restored.

`run_all.py` GREEN: build check, 29/29 unit packages, 30 scenarios.

**Not done here:** C17 (translucent popups, 92%); the scale-matrix goldens
(C12); a pass at 1.35 on the NUC.

**Catalogue trimmed (operator, 2026-10-25).** Only the Camellia pair and
libcosmic's built-in pair are bundled now. Newspaper, Rosé Pine, Lyan
Light, Cupertino Dark/Light and Goblin Dark/Light were deleted along with
their labels, build inputs and tests. The provider's tests that had used
them as stand-ins now use cosmic-dark/light, and the window-hint and
light-accent behaviours they covered have tests of their own. C10's
ratchet is down to two deliberate entries, camellia-light's ring against
the fallback desktop and cosmic-light's unfocused title. `run_all.py`
GREEN: 29/29 unit packages, 30 scenarios.

