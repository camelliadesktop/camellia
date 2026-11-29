# C13 — Per-mode theme extension

**Status: DONE — built, tested and QA'd on FEMU 2026-10-24 (§7).** Epic C, phase A, after C10
([c10_theme_spec_and_lint.md](c10_theme_spec_and_lint.md)).

## 1. Problem

The Camellia extension to the theme (`camellia_settings/src/theme.rs`
`Extension`) holds what cosmic-theme has no word for: the desktop colour,
the drop shadow, the bar-menu gap and the fonts. It is **one value for both
modes**. So light mode gets camellia-dark's slate `#0d1011` desktop and a
shadow tuned for dark. K9's FEMU QA showed the slate swatch in light mode,
and C10's lint fails two light themes against it.

## 2. Goals and non-goals

**Goals:**
- `desktop_bg` and `shadow` held per mode, a dark half and a light half.
- Each half edited explicitly by mode.
- Old stores load unchanged in effect.

**Non-goals:**
- **Tuning the light shadow:** the light half starts as a copy of the dark
  one (operator, 2026-10-24); C11 sets the macOS-style soft light shadow.
- **Per-mode `bar_menu_gap` and fonts:** they are not mode-dependent and stay
  shared.
- **Per-theme extension defaults:** per mode is enough. The desktop default
  is what differs, and a theme follows its mode's default.

## 3. Decisions (operator, 2026-10-24)

1. **Light desktop default `#c8c6c3`**, a fixed soft grey below every light
   header (1.18-1.63:1 against them), so a window's edge and shadow still
   read. Dark keeps `#0d1011`.
2. **The ring conflict goes to C11.** No mid-brightness ring can reach 3:1
   against both a near-white header and a grey desktop. Against `#c8c6c3`,
   four light themes' rings fail C10's `C-ring-desktop` (camellia-light
   1.47, cupertino-light 2.36, goblin-light 2.21, lyan-light 2.34); they go
   on the ratchet, owned by C11's ring decision. cosmic-light and Newspaper,
   which failed against the slate, now pass (5.23, 12.32).
3. **Light shadow = dark shadow** until C11.
4. **The FIDL names the mode.** `SetShadow` and `SetDesktopBackground` gain
   `prefer_dark`, like `Customize`. In-tree clients (the Settings app,
   `settings-ctl`) change with them.

## 4. Design

**State** (`theme.rs`):

```
Extension { dark: ModeExtension, light: ModeExtension, bar_menu_gap, fonts }
ModeExtension { shadow: Shadow, desktop_bg: Option<Color> }   // None = follow the theme
```

`chrome_from(theme, ext)` takes the half matching `theme.is_dark`, so the
published `Chrome` (the WM's input) is unchanged in shape and carries the
active mode's values, as before.

**Migration.** A store written before C13 has `ext: (shadow, bar_menu_gap,
desktop_bg, fonts)`. It deserialises through a compatibility shape:
- old `shadow` becomes both halves' shadow;
- old `desktop_bg` becomes both halves' desktop, **except** when it equals
  the old default slate. Every pre-C13 store serialised that value whether
  or not anyone chose it, so the slate is read as "never chosen": dark keeps
  the slate and light takes its new default.

A store carrying both the new halves and the old fields reads the new
halves. The store is rewritten in the new shape on its next write, never on
load. This matters because the golden harness compares the stored file with
its pin.

**FIDL** (`camellia.settings`): `SetShadow { prefer_dark, shadow }` and
`SetDesktopBackground { prefer_dark, color }`. Clients:
- **The Settings app** edits the active mode's half (its Appearance page
  already shows the active `Chrome`).
- **`settings-ctl`:** `theme desktop <#rrggbb|theme> [dark|light]` and a new
  `theme shadow <margin> <offset> <focused> <unfocused> [dark|light]`. With
  no mode given, both use the active one.

**WM observability.** A new Inspect node, `root/theme/`, publishes what the
WM applied: `is_dark`, `desktop` (hex), `shadow_margin`,
`shadow_opacity_focused`. It is set where the theme snapshot is applied, so
a test can wait on the WM rather than the provider.

## 5. Tests

- **Unit (`camellia_settings`):**
  - each mode's half reaches the derived `Chrome`, and setting one half
    leaves the other alone;
  - migration: the old default slate gives light its new default, a
    customised colour reaches both halves, and the old shadow reaches both;
  - a new-shape store round-trips.
- **C10 lint:** the spec sheet's light rows move, and the ratchet changes as
  §3 says (two entries leave, four arrive).
- **T3 scenario `theme_per_mode`:** set a distinct desktop and shadow for
  each mode through `settings-ctl`, switch modes, and wait on the WM's
  `theme/desktop` and `theme/shadow_margin` each way; the teardown restores
  the harness's pinned values. The harness gains a `theme` step (a
  `settings-ctl theme ...` command).
- `run_all.py` green.

## 6. Performance and security

A mode switch already re-derives the theme. This adds no work, and the
WM's Inspect node is updated only on a theme change. No routing change; the
FIDL change stays inside the privileged `ThemeManager`.

## 7. Close-out (2026-10-24)

**Built as designed:**
- `ModeExtension` halves with `ExtensionWire` migration (`theme.rs`);
- `prefer_dark` on `SetShadow` and `SetDesktopBackground`;
- Settings app calls pass the active mode;
- `settings-ctl theme desktop ... [dark|light]` and the new
  `theme shadow ...`;
- the WM's `root/theme/` Inspect node;
- the harness's `theme` step and the T3 scenario `theme_per_mode`;
- the harness pin `golden_theme.ron` rewritten in the per-mode shape.

**Evidence:**
- `fx test camellia_settings_tests camellia_wm_tests
  camellia_settings_app_tests` green. The new unit tests cover both halves,
  the slate-means-default migration, a chosen colour and `None` reaching
  both halves, and halves winning over stale global keys.
- C10's ratchet moved as §3 predicted. cosmic-light and Newspaper's
  `C-ring-desktop` cleared (5.23, 12.32). camellia-light, cupertino-light,
  goblin-light and lyan-light's arrived (1.47, 2.36, 2.21, 2.34), owned by
  C11. The ratchet holds 11 entries, and the spec sheet was regenerated.
- `theme_per_mode` passed three runs in a row, each followed by the
  shadow-sensitive `focus_pair` golden at `worst=0`, so its teardown
  restores the harness pin.
- `run_all.py` GREEN: build check, 29/29 unit packages, 28 scenarios.
- **FEMU, packaged defaults:** the WM's `theme/desktop` reads `#0d1011` in
  dark mode and `#c8c6c3` in light, and light mode with no wallpaper shows
  the soft grey.

**Two harness lessons:**
- The device runs a `settings-ctl` `-c` command through a shell, so the
  `#` of an unquoted colour starts a comment. The `theme` step now quotes
  each word.
- A hand-run `settings-ctl` edit between harness runs lands in the
  operator's real store. The harness then saves and restores it faithfully,
  so it looks like a scenario leak. It happened once during this QA and was
  put back.

