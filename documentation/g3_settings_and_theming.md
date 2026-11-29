# G3 -- Settings and theming: `camellia_settings`, `camellia.settings`, and every consumer

*Design, 2026-09-12. Covers G3, G3a and G3b together (Tier 0 is subsumed:
there is no static tier once a live provider exists), plus G1a, which is
unrelated arithmetic the same build pass corrects. **Widened the same day
(§8):** the provider also owns every remaining `camellia.toml` setting, so the
library is `camellia.settings` rather than `camellia.settings` and the file is
retired. Build, unit tests and FEMU QA follow the recipe.*

**Decisions taken 2026-09-12** (operator): wire carries the derived Theme plus
a typed chrome table; a dedicated session component; COSMIC's dark/light/mode
model; every colour, radius, ring width, gap, shadow, the desktop backdrop and
shell-surface backdrops fold in; the muted grey is derived as disabled text
over `background` and measured; the ring is as thin as the theme says; the two
cosmic-themes.org files below (Newspaper, Rose-Pine) are bundled -- the site's
submissions carry no copyright claim, checked by the operator; and **all
behaviour settings fold in too** (§8).

## 0. Facts the design rests on (verified in source)

1. **A cosmic-themes.org file is a `cosmic_theme::ThemeBuilder`, not a
   `Theme`.** It is the *source*: a palette (tagged `Light(..)` or `Dark(..)`),
   spacing, corner radii, and optional overrides (`bg_color`, `accent`,
   `window_hint`, `gaps`, `active_hint`, ...). `ThemeBuilder::build()` derives
   the full `cosmic_theme::Theme`: `background`/`primary`/`secondary`
   `Container`s (each with `base`, `on`, `divider`, `component`), ~15
   `Component`s (`accent`, `button`, `destructive`, ...) each with
   base/hover/pressed/disabled/on/border states, plus `is_dark`, `spacing`,
   `corner_radii`, `gaps`, `active_hint`, `window_hint`. The derived `Theme`
   is what libcosmic consumes and it is `Serialize + Deserialize`
   (`cosmic-theme/src/model/theme.rs:51`).
2. **libcosmic already owns the live-restyle path.**
   `Action::SystemThemeChange(keys, Theme::system(Arc<Theme>))`
   (`forks/libcosmic/src/app/cosmic.rs:683, :972`) restyles a running app; it
   is fed by `Core::watch_config::<cosmic_theme::Theme>` in the app's
   subscription (`cosmic.rs:660`). **On Fuchsia that feed is dead**:
   `watch_config` is `cosmic-config` over `dirs` + `notify` (inotify), neither
   of which exists here, so `system_preference()` falls to `Theme::dark()` and
   every app logs `System theme: None`. The runtime does not need to invent a
   restyle; it needs to feed the one that exists.
3. **The theme file already carries the window manager's numbers.**
   cosmic-comp reads `active_hint` as the focused-window border width,
   `window_hint` as the override colour for that border (else the accent),
   and `gaps` as `(outer, inner)`. **A window's corner radius is
   `radius_s + 4` when `radius_s >= 4`, else `radius_s`**
   (`cosmic.rs:1821`) -- the `12` C2 read out of libcosmic is `8 + 4`. Popups
   use `radius_m` unchanged (A8 §17.1). So Newspaper (`radius_s = 2`) gives
   near-square windows and Rose-Pine (`radius_s = 8`) gives 12, and the ring
   and shadow textures must be re-baked from the same formula.
4. **The chrome colours C2 §11 measured off libcosmic's own CSD header are
   theme values:** header bg `#1B1B1B` = dark `background.base`, focused
   glyphs `#63D0DF` = dark `accent.base`, title text = `background.on`. The
   mapping the WM needs is therefore already known, not invented.
5. **Every shell client and applet is an ordinary libcosmic application**
   (E2, A8 phase 4), so the panel, the system menu, the clock and its popover
   restyle through exactly the same runtime path as any app. There is no
   second consumer class to design.

## 1. Goals and non-goals

**Goals.** One theme, chosen once, seen everywhere: application content
(libcosmic), WM chrome (header, controls, ring, shadow, corners), popups,
shell surfaces, applets, the desktop backdrop, and tiling gaps. **Live**: a
change restyles every running client and the WM without a relaunch. The
model is cosmic-theme's, unmodified, so a cosmic-themes.org file is a valid
input as-is.

**Non-goals (this task).** The settings/appearance app (its protocol surface
is designed here so it can be built later without protocol churn). Wallpaper
(G5). Fonts -- `FontConfig` choice stays where K2 put it, and font *bytes* come
from `fuchsia.fonts.Provider` regardless of theme. High-contrast themes are
carried by the model for free but not QA'd here.

## 2. Architecture

```
  cosmic-themes.org .ron  --+
  bundled defaults .ron   --+--> camellia_settings (session child)
  settings app (later)  ----+     ThemeBuilder::build() runs HERE, once
                                  | camellia.settings.Theme.Watch()  (hanging get)
                +-----------------+-------------------+
                v                 v                   v
          camellia_wm        winit_fuchsia_runtime   (iced_fuchsia later)
          typed chrome table  full derived Theme -> Action::SystemThemeChange
          -> textures, header,   -> every libcosmic app, panel, applet, popup
             ring, shadow, gaps
```

### 2.1 The provider: `camellia_settings`

A **dedicated session child** with its own `/data`: the single writer of theme
state, independent of the compositor's lifetime (H7 restart resilience keeps
its watchers), and the one process that links `cosmic-theme` + `palette`.

State it holds (the COSMIC model, decision 3):

```
dark:  ThemeBuilder     // the chosen dark theme
light: ThemeBuilder     // the chosen light theme
mode:  { prefer_dark: bool }   // which is active
ext:   CamelliaExt      // §2.3 -- shadow, desktop backdrop policy
```

It publishes **the derived active theme** only. Consumers never see the pair
or the mode; a mode flip is just a new active theme to them.

**Persistence:** `/data/theme.ron` holding `{ dark, light, mode, ext }` (and `/data/config.ron` for §8),
written atomically on every change; absent on first boot, in which case the
bundled defaults apply and nothing is written until something is set.

**Bundled themes:** the provider's package carries `cosmic-dark.ron` and
`cosmic-light.ron` (libcosmic's own defaults) plus a small curated set from
cosmic-themes.org (Newspaper, Rose-Pine, ...) under `data/themes/<name>.ron`,
selectable by name. **Licence check before bundling:** cosmic-themes.org
themes are user submissions; their terms must be confirmed and recorded in
NOTICE per LICENSE §4, exactly as cosmic-wallpapers will be. If a theme's
terms are unclear it is not bundled -- a user can still import it.

### 2.2 The protocol: `camellia.settings` (one library, within the budget)

```fidl
library camellia.settings;

/// Everything the window manager paints from. Derived by the provider from
/// the same `Theme` object the `ron` field carries, so the two cannot drift.
type Chrome = table {
    1:  is_dark bool;
    2:  accent Color;              // Theme.accent.base
    3:  ring_focused Color;        // window_hint, else accent.base
    4:  ring_width uint32;         // active_hint
    5:  header_bg Color;           // background.base
    6:  header_on Color;           // background.on   (title text, controls)
    7:  header_muted Color;        // background.component.disabled or neutral_5 -- see §3
    8:  surface_bg Color;          // background.base (panel, shell surfaces)
    9:  desktop_bg Color;          // background.base (until G5)
    10: window_radius uint32;      // radius_s + 4 if radius_s >= 4 else radius_s
    11: popup_radius uint32;       // radius_m
    12: gaps_outer uint32;         // gaps.0
    13: gaps_inner uint32;         // gaps.1
    14: shadow Shadow;             // §2.3 Camellia extension
};

type Shadow = table {
    1: margin uint32;  2: offset_y int32;
    3: opacity_focused float32; 4: opacity_unfocused float32;
    5: color Color;
};

type Color = struct { r float32; g float32; b float32; a float32; };  // sRGB, 0..1

type Snapshot = resource table {
    1: generation uint64;          // monotonic; consumers can dedupe
    2: name string:128;            // the active builder's name
    3: chrome Chrome;
    4: theme fuchsia.mem.Buffer;   // RON of the derived cosmic_theme::Theme
};

/// Unprivileged. Routed to everything that draws.
@discoverable
closed protocol Theme {
    /// Hanging get, E0's contract: first call answers immediately, later
    /// calls park until the active theme changes.
    strict Watch() -> (Snapshot);
};

/// Privileged. Routed only to the settings app when it exists.
@discoverable
closed protocol ThemeManager {
    strict ListThemes() -> (struct { themes vector<ThemeInfo>:64; });
    strict SelectDark(struct { name string:128; }) -> () error SelectError;
    strict SelectLight(struct { name string:128; }) -> () error SelectError;
    strict SetMode(struct { prefer_dark bool; }) -> ();
    /// Import a ThemeBuilder .ron; validated by building it. Stored by name.
    strict Import(resource struct { name string:128; ron fuchsia.mem.Buffer; })
        -> () error ImportError;
    strict SetShadow(struct { shadow Shadow; }) -> ();
};
```

Why a **table for `Chrome` and a VMO for the Theme** (decision 1): the WM
parses no RON and links nothing cosmic; a libcosmic client deserialises the
VMO straight into `cosmic_theme::Theme` and hands it to `Theme::system(..)`,
which is the exact object libcosmic's own path expects. The derived Theme is
~20-40 KB of RON -- fine in a VMO, wrong in a FIDL string.

Why **`Watch` on an unprivileged protocol and everything else on a
privileged one**: routing is the privilege boundary (E1 §7.5). `Provider` goes
to `camellia_wm`, `#shell`, `#elements` and onward to `#applets`; `Manager`
goes to nothing today and to the settings app later. `generation` is what lets
a consumer that reconnects (H7) tell "same theme" from "changed while I was
away".

### 2.3 Camellia extensions (what cosmic-theme has no word for)

cosmic-theme models no drop shadow; cosmic-comp keeps shadows in its own
config. Decision 4 folds Camellia's shadow parameters into the provider as an
extension struct *beside* the Theme, not inside it, so a cosmic-themes.org
file stays valid input and a Camellia theme file is a superset. The desktop
backdrop is `background.base` per decision 4 -- **with C3 §10 on the record:**
a shadow is multiplicative darkening, so over Rose-Pine's `#19172400`-ish
backdrop it is nearly invisible, and the real remedy is G5's wallpaper. The
mid-grey desktop was a placeholder chosen for shadow visibility; the theme
replaces it.

## 3. The mapping: every `camellia.toml` key that moves

| `camellia.toml` today | Source in the theme | Notes |
|---|---|---|
| `ring_focused_color` | `window_hint` else `accent.base` | cosmic-comp's rule |
| `ring_muted_color` | `background.component.disabled` (neutral, see below) | unfocused = muted, C4 |
| `ring_width`, `floating_border` | `active_hint` | must move together (C5) |
| `corner_radius` | `radius_s + 4` (if `>= 4`) | libcosmic's own formula |
| `popup_corner_radius` | `radius_m` | A8 §17.1 |
| `focused_color` (header bg) | `background.base` | C2 §11 measured this |
| `title_text_color` | `background.on` | |
| `control_accent_color`, `close_button_color` | `accent.base` | |
| `unfocused_color` (unfocused text + glyphs) | muted neutral | see below |
| `resize_handle_color` | `accent.base` at handle opacity | |
| `background_color` (desktop) | `background.base` | decision 4; C3 §10 caveat |
| `[[shell_surface]] background` | `surface_bg` = `background.base` | key **removed** from config |
| `[layout] inner_gap`, `outer_gap` | `gaps.1`, `gaps.0` | live relayout |
| `shadow_*` (5 keys) | `Shadow` extension | provider-owned, defaults = today's values |

**The muted grey.** C2 §11 measured `#6E6E6E` for everything unfocused, and C4
gave the muted ring the same value. It is not a named cosmic-theme field; it
is close to libcosmic's *disabled* text over `background`. The provider
derives `header_muted` as `background.component.on_disabled`-equivalent and
the build measures it against a libcosmic CSD header in the **unfocused**
state -- the C2 §11 method, which is the only honest one (`#6E6E6E` was itself
measured, not derived).

**What stays in `camellia.toml`:** everything that is behaviour rather than
look -- keybindings, input feel, animations, `[scale]`, `[layout]` policy
(`live_resize`, `detach_parked`), shell surface placement (anchor, size,
zone), workspaces, struts. Header *metrics* (47/32/16/8/7) also stay: they are
libcosmic layout constants, not theme values, and the theme's `spacing` does
not feed a header bar.

**Migration:** the moved `[theme]` keys are deleted from the packaged config
and **ignored with one WARN each** if present in a device's `/data` copy, so
the standing no-auto-recopy trap costs a log line rather than a wrong colour.

## 4. Consumers

### 4.1 `camellia_wm`

Connects to `Provider` at bring-up, `Watch`es on the fasync loop, and treats a
`Snapshot` as a **config event** -- it enters through the same seam
`apply_config` uses, so G1's scale multiply, `chrome_restyle_pending`, and
every reconciler already downstream of a config reload run unchanged. Until
the first snapshot arrives the WM paints with its compiled-in defaults (today's
values), so a missing provider degrades to the current look, never to nothing.

What a snapshot changes, and the mechanism each already has:

* **Colours** (header, title text, controls): `chrome_restyle_pending` (B6's
  live-reload fix) re-rasters every title tile. Ring focused/muted colours:
  the ring is *two co-located slice sets* (C5), so a colour change re-bakes the
  65 KB four-band texture once and every window follows through
  `SetImageSampleRegion` -- no per-window raster. Shadow colour/opacity: one
  texture re-bake, `SetOpacity` per window.
* **Radius**: the corner mask (C2), the ring bands (C5), the shadow ring (C3)
  and the popup shadow (A8) are all baked from one radius at bring-up. That
  bake moves behind a `rebake_for(theme)` that runs on change; D3a's
  `rendered_caps` companion check already re-rasters header caps when the
  rounding changes, and it was written for exactly this.
* **Ring width / floating border**: a `Reconfigure` (E1's config-diff shape)
  -- both values move together, then one layout pass.
* **Gaps**: `layout_tiles` reads them; a change is one relayout, animated
  through D2c's `prepare_layout_change` in tiling mode so windows travel.
* **Desktop and shell backdrops**: `SetSolidFill` per surface (C0 decision 8
  applies: linear floats).

**No fade for a theme change.** D4's crossfade exists but a whole-desktop
restyle re-rasters headers, which cannot crossfade (D4's own limitation), so
half-faded chrome would read as a glitch. Everything snaps on one present.

### 4.2 `winit_fuchsia_runtime` -> every libcosmic client

The runtime `Watch`es on its fasync worker (E2a's rule: tokio cannot await a
Zircon handle), deserialises the VMO into `cosmic_theme::Theme`, and delivers
it to iced through **the path libcosmic already has**: the app's own
subscription in `cosmic.rs:660` maps a theme update to
`Action::SystemThemeChange`. The one fork edit is to make that subscription's
*source* pluggable on Fuchsia:

```rust
// forks/libcosmic/src/theme/mod.rs  (cfg(target_os = "fuchsia"))
pub fn set_theme_source(source: Box<dyn Fn() -> Subscription<Arc<CosmicTheme>> + Send + Sync>)
```

installed by the runtime at bootstrap (the `set_exit_barrier` shape from A8
§23), consulted by `cosmic.rs`'s subscription instead of the dead
`watch_config` calls. It inherits every downstream effect of a real COSMIC
theme change -- restyle, relayout, header recolour, the CSD window's corner
mask (`cosmic.rs:1821`) -- with no application source change.

The **first** snapshot must land before the first frame: bootstrap already
blocks on one FIDL round trip (G1's `WatchScale`); the theme's first `Watch`
joins it, so an app never draws in `Theme::dark()` and then flips. The panel,
the system menu, the clock applet and its popover are all this path.

`iced_fuchsia` (the non-libcosmic runtime) is **out of scope**: it has no theme
model to feed. Recorded, not designed.

### 4.3 Popups and shadows

A popup's client pixels restyle via 4.2; its WM-side shadow re-bakes at the
new `radius_m`. The two must change on the same present or C6 §10's crescent
appears for a frame; the WM applies the popup radius in the same
`rebake_for` as the window radius.

## 5. G1a, folded in

Unrelated arithmetic, corrected in the same pass because both halves live in
the files this task edits. `winit-fuchsia`'s `create_window` converts
`surface_size` with `to_physical(1.0)` and overwrites the runtime-registered
size, so every first frame is `1/factor` too small; the WM then treats the
reported size as logical and scales it back up. **Both corrected together:**
`create_window` uses the window's real scale factor, and `RegisterPreferredGeometry`
takes the value it is sent as logical *because the client now sends logical*.
Acceptance is a device measurement either side (first-frame size, applied
preferred geometry) at `factor = 1.0` and `1.2`, plus B8's ten crops.

## 6. Build plan (each step leaves a working desktop)

1. **`camellia_settings` + `camellia.settings`**: the component, `Provider.Watch`,
   bundled defaults, derivation, the typed `Chrome` table, persistence.
   Pure half: builder -> `Chrome` mapping (the radius formula, the ring-colour
   rule, the muted derivation), tested against the two cosmic defaults and the
   two example files above. Session routing.
2. **WM consumer**: `Watch` -> config event; `rebake_for`; the key migration
   with WARNs; shadows and gaps. Acceptance: B8's ten crops **unchanged** with
   the provider serving `cosmic-dark` (the theme *is* today's values by
   construction, so this is a refactor with a golden).
3. **Runtime consumer + the fork hook**: `set_theme_source`, first-snapshot
   gating at bootstrap. Acceptance: every app logs the theme name instead of
   `System theme: None`; a CSD header's colours equal the SSD header's, measured.
4. **Live switch**: a `Manager` call (driven by `ffx` against a debug-only
   `camellia_settings_ctl` tool until the settings app exists) flips mode or
   selects Rose-Pine / Newspaper; everything on screen restyles on one present.
5. **G1a.**

**FEMU acceptance for the whole task:** with Newspaper active, windows are
near-square, the ring is Newspaper's accent, the panel and the clock popover
are light, gaps are `(0, 12)`; switch to Rose-Pine at runtime and every
running window, the panel, an open popup and the desktop restyle together,
with the ring's corner arc matching the window's at the new radius and no
crescent at any corner; B8 at `cosmic-dark` is bit-exact to today.

## 7. Risks and open items

* **Theme-driven radius vs. C2's fit guard**: `radius_s = 2` is below the
  `x < 4.0` branch, so windows are 2 px rounded; the corner mask and nine-slice
  arithmetic have never run below 8. The pure tests get a `radius = 2` and
  `radius = 0` case before the WM consumer lands.
* **Ring width from `active_hint`**: Newspaper says 1, Rose-Pine 2, today is 4.
  The ring is drawn *inward* and fills the `floating_border` gutter (C5), so
  both move together -- a 1 px ring is legal and will look thin; that is the
  theme's choice, as it is on COSMIC.
* **`gaps` in floating mode** is meaningless; only tiling reads it.
* **A dark backdrop hides shadows** (C3 §10); accepted by decision 4 pending
  G5.
* **Licensing of bundled cosmic-themes.org files** must be confirmed before
  they ship (§2.1).

## 8. Everything else in `camellia.toml`, and why it moves too

Asked directly: *can the rest of the file fold into the same provider so
`camellia.toml` becomes obsolete?* Yes, and the argument is stronger than
tidiness. What remains after §3 is **behaviour** -- `mod_key`, `[scale]`,
`[layout]` policy, `[animations]`, `[input]`, `[[shell_surface]]` placement,
`[workspaces]`, `[dock]`, `[keybindings]` -- and its only consumer is the
window manager (plus E3/E4 for `[dock]`). Serving it from the provider buys
three things a file cannot:

1. **Push, not poll.** `Config.Watch` is a hanging get, so a change reaches
   the WM the moment it is made. That closes **H8** (live reload was
   keyboard-gated: the WM only re-read the file on a key event) as a side
   effect rather than a task.
2. **The `/data` copy trap dies.** The packaged file was copied to `/data`
   once and never re-synced, which C2, B8, C6a and E1 each paid for. The
   provider holds **compiled-in defaults under user overrides**, so a new
   packaged default reaches a device that already has settings, and a key
   nobody set never shadows one.
3. **One writer.** Theme and behaviour are edited through one `Manager`
   surface by one settings app, and **H7** (a WM restart) reloads everything
   from a live provider instead of a file.

### 8.1 The library becomes `camellia.settings`

One library, occupying the budget slot `camellia.theme` held -- the budget
counts libraries and this replaces rather than adds. Four protocols:

```
Theme          Watch() -> Snapshot                       unprivileged   (§2.2, unchanged)
ThemeManager   List/SelectDark/SelectLight/SetMode/Import/SetShadow   privileged
Config         Watch() -> (Settings)                     WM, and E3/E4 for the app registry
ConfigManager  Set(Settings) / Reset()                   privileged
```

`Settings` is one FIDL table mirroring today's TOML sections
(`scale`, `layout`, `animations`, `input`, `keybindings`, `shell_surfaces`,
`workspaces`, `dock`), each an optional sub-table so a partial `Set` is a
merge. **Two things are deliberately not in it:** the header metrics
(47/32/16/8/7 are libcosmic layout constants -- a different header height
would be a libcosmic change, not a setting -- so they compile in), and
`[struts]`, which E1's shell surfaces made redundant and which is dropped.

### 8.2 What it costs

**The window manager gains a startup dependency.** `mod_key`, the keybindings
and `[scale] factor` (startup-only, G1) must be known before the first
layout, so the first `Config.Watch` joins bring-up with a bounded wait, and
the compiled-in defaults apply if the provider never answers -- the same
shape clients already run for `WatchScale`. A missing provider therefore
degrades to today's look and today's bindings, never to a dead desktop.

**B8's harness changes once.** It installs its own `camellia.toml` over `ssh`
for determinism; it will install the provider's store (`/data/config.ron` +
`/data/theme.ron`) the same way, or call the managers through `ffx`. No golden
changes: the harness's config *is* today's defaults.

**`camellia.toml` is deleted, not migrated.** Nothing on a device is worth
carrying across; the packaged defaults become the provider's compiled-in
defaults, key for key, with the same values. The standing memory that the
file was never auto-re-copied becomes moot rather than fixed.

### 8.3 Store format

RON, one file per domain (`theme.ron`, `config.ron`), written atomically.
cosmic-config's own dialect, so a theme file and the settings store read the
same way and a future `Import` of a COSMIC settings fragment is a parse, not a
translation. There is **no developer file override**: an operator without the
settings app drives the two managers through a debug-only
`camellia_settings_ctl` over `ffx`, which is also what step 4 of §6 uses for
the live-switch acceptance.

### 8.4 Build order, revised

§6 stands, with the provider step split: **(1a)** `camellia_settings` serving
`Config.Watch` with compiled-in defaults and the WM consuming it -- the
`camellia.toml` reader is deleted in the same change and B8 must pass
bit-exact, which is the refactor guard; **(1b)** the theme half as §6 step 1.
Then §6 steps 2-5 unchanged.

## 9. Build results, phase 1a (2026-09-12)

**Landed:** `fidl/camellia.settings` (`Config`/`ConfigManager`),
`camellia_settings` (the component, `store.rs` pure with 11 tests, an eager
session child with its own `/data`), the WM's `settings.rs` client, and the
retirement of `camellia.toml` -- file, packaged resource, `toml` dep, the copy
on first run, `check_reload_config` and its call in `process_key_event`. B8's
harness now writes the provider's override store as a three-line fragment. WM
suite 609/609, provider 11/11, harness 26/26.

**On device:** `camellia_settings starting` -> `serving the defaults` ->
`camellia_wm: G3: configuration generation 1 received at bring-up` -> applied
at scale 1.20; after the harness wrote its store and restarted, `restored
overrides from /data/config.ron` and applied at scale 1.00. **B8: 10 of 10
crops pass** with nine at `worst <= 3`. The tenth, `corner_bottom_right`,
failed by 19 pixels (<= 8) on the ring's outer arc, all lighter -- **the C3
§12.2 caster subtraction of 2026-09-09**, which removed shadow ink under the
window's own rounded corner and was never recaptured; the offset pushes the
shadow down, which is why only a bottom corner shows it and the top-left crop
was unmoved. Recaptured that one crop alone (the other three in the scenario
were passing and were put back). G3 itself changes no pixel arithmetic, and
the run says so.

**Three things the build changed about the design:**

1. **The wire carries a RON document, not a typed table** (§8.1 said table).
   The config model lives in the WM (`AppConfig`, ~50 keys interleaved with
   `layout::shell` types); mirroring it in FIDL means three definitions to keep
   in step for no consumer that needs the types. The provider is a document
   store with a hanging get -- which is what a settings daemon *is* -- and the
   WM parses RON with the serde model it already had. A typed surface can be
   added when the settings app needs field-level editing.
2. **`ron::Value` cannot tell a struct from a map**, and RON's deserializer
   accepts nothing but `(` for one and `{` for the other. So the store carries
   its own emitter: a mapping whose keys are all identifiers is written as a
   struct, any other key forces a map, and one hint (`MAP_PATHS =
   ["keybindings"]`) covers a map whose keys happen to be identifiers
   (`"F1"`). That list is the only thing the provider knows about the document
   it serves.
3. **The WM embeds the same `defaults.ron`** the provider does, so a desktop
   with no provider is the identical desktop rather than serde's zero values --
   which differ from the shipped ones in exactly the places that hurt
   (`duration_scale`, `live_resize`, the panel, every keybinding). The
   packaged-config test now parses that document and holds it to the code
   defaults, as it held the TOML.

**Promoted `ron` to a direct third-party dep** with exactly `lilt`'s result:
two `group` stanzas in `BUILD.gn`, nothing else; blessed in `cargo-toml.patch`.

## 10. Build results, phase 1b and the WM consumer (2026-09-12)

**1b landed:** `Theme`/`ThemeManager`, the provider's `theme.rs` (COSMIC's
model, the catalogue, `chrome_from`, persistence; 11 tests), Newspaper and
Rose-Pine bundled, `cosmic-theme` promoted to a direct dep with `lilt`'s exact
result. **Every colour C2 §11 measured off libcosmic's own header now
derives from cosmic-dark**, pinned by test: `#1b1b1b`, `#63d0df`, `#e7e7e7`
-- and `#6e6e6e`, which is **libcosmic's unfocused-header rule**
(`component.on` at alpha 0.5 over `base`, `theme/style/iced.rs:553`), not the
`on_disabled` §3 guessed (that derives `#c0c0c0`). Reading the rule out of the
source beat naming a field. `bar_menu_gap` rides the extension block.

**The WM consumer landed as an overlay, not a second path.** `overlay_theme`
writes the chrome table over the configuration's `theme` section in design
units (fourteen assignments), and then `scale_config_in_place` and every
reconciler run exactly as they did when the numbers came from a file. The
configuration's own `theme` keys stay in the schema as the **fallback for a
desktop with no provider** -- so they are not deprecated-with-a-warning as §3
proposed; they are the look until a theme arrives, which is a cleaner rule.
The first theme is overlaid before the first apply, so the desktop never
paints the fallback and flips. Unit-tested from both ends: cosmic-dark over the
defaults moves *only* the ring and the resize handle (the packaged lavender
was never a theme value), and a square-cornered thin-ringed theme re-derives
every dependent number.

**The dark desktop found a colour defect older than the theme.** With the
backdrop at the theme's `#1b1b1b` every crop changed, and the fill measured
**20**, not 27 -- as did the panel's backdrop, which had been 20 since E2 with
nobody measuring. `srgb_to_linear` used the module's 2.2 approximation on the
argument that the round trip lands within one quantisation step; true at mid
grey (128 -> 129), where it was checked, and seven steps wrong near black,
where Vulkan's exact piecewise decode disagrees with a power encode most. It
is now the exact sRGB EOTF (the alpha ramp keeps the approximation: an opacity
has no decoder on the other side to disagree with). Both fills now land on 27.
*A stronger visual exposes an older, quieter defect* -- the C5 close-out's
rule, again.

**B8 recaptured, all ten, deliberately:** the desktop is the theme's
`#1b1b1b`, the focused ring is the accent `#63d0df` rather than the packaged
lavender, and the muted ring/unfocused chrome is `#6e6e6e` as before. Two
observations the operator should look at: **a header bar and the desktop are
now the same colour**, so a window reads by its ring and shadow alone; and
the shadow over `#1b1b1b` measures 25-26 against 27 -- C3 §10's prediction,
accepted in decision 4 pending G5's wallpaper.

One capture anomaly: a `floating_ssd` frame came back entirely black once
(0,0,0 across 1920x1080, distinct from the 27 desktop) and the harness's
two-identical-frames settle accepted it. Not reproduced on the recapture;
noted for B8, not chased here.

## 11. Build results, steps 3-4: the runtime feed and the live switch (2026-09-12)

**The runtime feed.** `winit_fuchsia_runtime::theme` takes the first
`Theme.Watch` at bootstrap beside `WatchScale` -- before the application's
`Settings::default()` asks libcosmic for the system theme -- deserialises the
VMO into `cosmic_theme::Theme` (the runtime's one job with the document), and
pumps every later snapshot. `Chrome.bar_menu_gap` rides along and
`popup::bar_menu_gap()` replaces the constant; the panel and the clock read it
when a menu opens.

**The fork edit is a source, not a path.** `cosmic::theme::fuchsia` holds a
`ThemeSource { current, subscribe }` the runtime installs. Four places consult
it, each behind `cfg(target_os = "fuchsia")`: `system_preference()`,
`system_dark()` and `system_light()` answer with the served theme (the
provider owns dark/light, so both readers return whatever is in force);
`Core::default()` takes `system_theme_mode.is_dark` from it, because
libcosmic's own `SystemThemeChange` **drops a theme whose mode differs from the
app's** and the default mode is dark, which would have made every light theme
vanish silently; and the app subscription gains one `Action::CamelliaTheme`,
whose handler sets the mode and then re-enters `SystemThemeChange` -- so every
downstream effect of a real COSMIC theme change (restyle, relayout, header
recolour, the CSD corner mask) is inherited rather than re-implemented.
libcosmic's optional `ron` is off in this build, which is why the runtime
parses and the source carries `Arc<Theme>` rather than text.

**`settings-ctl`** (`camellia_settings_ctl`) is the debug client of the
privileged managers until the settings app exists: a never-eager session
child that exists to be a *namespace* the managers are routed into, and a
binary run inside it with `ffx component explore -l namespace --tools` -- the
mechanism B8 uses to reach the in-tree `input` tool. `-l namespace` is the
detail: without it the tool sees the explore shell's `/svc`, not the
component's, and connects to nothing.

**On FEMU, all live, no restart:**

```
settings-ctl theme select-dark rose-pine
  camellia_settings: theme is now rose-pine (generation 2)
  camellia_wm:       theme "rose-pine" (generation 2) received; restyling
  camellia_panel:    theme "rose-pine" (generation 2, dark)
  clock applet:      theme "rose-pine" (generation 2, dark)
  desktop and panel backdrop measured (25, 23, 36) = Rose-Pine's #191724, exactly
settings-ctl theme select-light newspaper; settings-ctl theme mode light
  generation 4, all four consumers; desktop measured (245, 242, 232) = #f5f2e8
  radius 2, ring width 1: no C3/C5 texture refusal, WM running
```

The two example files from the design are therefore both proven on device:
one exercises `window_hint` and a radius below C2's guard, the other a
non-default gap and ring width. What is *not* yet measured is the operator's
half -- whether the apps, the menu and the popover **look** restyled, whether
the ring's arc meets the window's at radius 2, and whether a dark theme's
shadow is as invisible as C3 §10 predicts. That is the FEMU pass.

## 12. The FEMU pass, and what Newspaper found (2026-09-12)

**Every step of §11's manual pass held**, per the operator: all consumers
restyle live on one generation, mode is a switch, the gap follows the theme,
and the selection persists across a restart. One defect, from the screenshot
attached to the report: under Newspaper, *"the border line seems to be above
the full extent of the window and shadow."*

**Measure the picture first.** The crop showed the 1 px ring, then three rows
of window colour, then the shadow. On the device with a window at
y 119..983: the ring's line at 982 (the rect's last row -- correct, and flush
on the other three edges too), then three rows of **desktop**, then the
shadow's bottom band at 986. The ring was innocent; under a light theme the
desktop and the window are the same colour, so a gap between a window and its
own shadow reads as the ring floating.

**The arithmetic.** C3 §12.1 made the shadow's bottom band `outset + offset_y`
tall so it climbs back to the window's edge past the offset, and clamped it to
the corner cell it sits beside, `outset + radius`. At scale 1.2 that is
`29 + 5 = 34` against `29 + 2 = 31` for Newspaper: three short. cosmic-dark's
radius 14 gives a 43 px cell and the clamp never bit -- **§12.1 assumed
`radius >= offset_y`** and nothing before a themable radius could say
otherwise. `NineSlice` now separates the corner's `inward` reach from the
`radius` that shapes the texture; a shadow reaches `max(radius, offset_y)`
inward, a ring its radius. Pinned for `(2, 5)`, `(0, 4)`, `(12, 4)`, `(2, 0)`.

**And a second one, found by reading the same code path:** the popup shadow's
geometry was set once at bring-up and never re-derived, so a theme's
`popup_radius` (Newspaper: 2) left every menu with a 16 px shadow arc around
a 2 px client corner -- C6 §10's crescent on every popup. It is re-rastered
in `reapply_config` beside the window shadow now.

The standing lesson, re-learned: the first radius that was not 12 broke two
things that were correct at 12. A themable value is a new *domain*, and
everything that was checked at one point in it needs checking at the edges.

## 13. G1a, and the close-out (2026-09-12)

**G1a.** `winit-fuchsia`'s `create_window` converted a logical `surface_size`
with a scale of **1.0**, storing the logical number as the window's physical
size; the runtime then registered that same number as the preferred geometry
and the window manager, rightly, read it as logical and scaled it. Two errors
cancelling into a correct final size -- with the first layout `1/scale` too
small in between, and every popup forced to ask in device pixels (E2 §12) to
dodge a blank undersized first frame. Corrected at the source: the window's
size is `to_physical(scale)`, and `on_window_created` now hands the runtime
the **logical** request, so the wire keeps G1's rule (a client asks in its own
units; the WM scales once). The two device-pixel workarounds in the panel and
the clock are plain logical requests again -- they *had* to change, or the
fix would double-scale every menu. Wire numbers on device unchanged (`720x560`
registered, `864x672` applied); B8 10/10 at `worst = 0`.

**B8 pins the theme store now.** The first run after the operator's theme
tour failed every crop by 217: the harness pinned the config store and not
the theme store, so it measured Lyan Light. It removes `theme.ron` for a run
(the provider's default is cosmic-dark, which the goldens are) and puts it
back afterwards.

**Close-out.** G3, G3a, G3b and G1a are done; H8 closed as a side effect
(§8). What landed, in one paragraph: `camellia_settings` is the single writer
of everything that used to be `camellia.toml` and of the theme, publishing
both by hanging get; the WM restyles from a typed chrome table overlaid on
its config; every libcosmic client restyles through libcosmic's own
`SystemThemeChange`, fed by one fork source; three cosmic-themes.org themes
ship beside libcosmic's two; and `settings-ctl` drives the privileged
managers until the settings app exists.

**Six things to remember.** (1) The wire carries the *derived* theme plus a
typed table for the WM, both from one object -- the WM links nothing cosmic
and parses no RON. (2) The four colours C2 measured off a CSD header all
derive from cosmic-dark, once libcosmic's own rules are read from source
rather than guessed (`#6e6e6e` is `component.on` at 0.5 over `base`, not
`on_disabled`). (3) A themable value is a new *domain*: the first radius that
was not 12 found the shadow's bottom band three pixels short and the popup
shadow never re-derived; the first colour near black found the fills seven
steps dark. (4) `SystemThemeChange` drops a theme whose mode differs from the
app's, and the default mode is dark -- `Core::default()` must take its mode
from the source or every light theme vanishes silently. (5) The provider
interprets nothing, and the one thing it knows about a document (`MAP_PATHS`)
exists because `ron::Value` cannot tell a struct from a map. (6) `ffx
component explore -l namespace --tools` is how to run a FIDL client inside a
component's namespace; without `-l namespace` it connects to nothing.
