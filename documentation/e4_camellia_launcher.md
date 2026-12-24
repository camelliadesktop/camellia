# E4 — `camellia_launcher`: the application launcher, and the app library

**Status:** built, unit-tested and verified on FEMU by verb 2026-09-19
(§13); the keyboard path awaits the operator's hand pass (§13.4).

> The list itself is replaced by a grid of icons with categories:
> [e4b_launcher_grid.md](e4b_launcher_grid.md).

A centred list of every application the desktop knows, filtered as you
type, opened from the dock's first button, the panel's system menu or
`Mod+Enter`, dismissed by `Escape`, an outside press or launching
something. And the thing it needs that does not exist yet: an **app
library** — the one list of names, icons, URLs and favourites that the
launcher, the dock and the Settings application read, served by the settings
provider like the configuration is.

The roadmap's E4 entry is superseded on two points, recorded here so the
history reads straight: it put the registry in `camellia.toml`, which G3
deleted (the registry is now a second settings document), and it described
the launcher as a full-screen overlay, which the operator replaced with a
centred surface in the style of Omarchy's launcher.

---

## 0. What was verified first

1. **A Fuchsia package carries no application metadata.** Our apps have an
   `APP_ID` and sometimes an `app_icon` name, both compiled into the binary;
   a package holds `meta/*.cm` and the ELF, nothing else. There is no
   `.desktop`, and `fuchsia.element.Manager` launches but cannot enumerate.
   A registry is therefore the only source of names and icons, in v1 and
   for as long as there is no package-metadata convention.
2. **Icons resolve by name** through K1's routed `/icons` (cosmic-icons),
   which covers every app we ship. A third-party app would have to ship its
   own SVG; the registry entry's `icon` field is where that pointer goes in
   v2 (§4.3), so v1 only has to leave room for it.
3. **`camellia.settings` already has the shape a library needs**: an
   unprivileged `Watch` to everything that draws, a privileged `*Manager` to
   the Settings application only, a packaged default document layered under
   per-user overrides (`store.rs` merges RON documents without interpreting
   them). A second document is the provider's pattern applied twice.
4. **The WM already has both dismissal gestures** (`keyboard.rs:299`
   Escape, `popup.rs:618` the outside press), but only for popups. And keys
   are forwarded to the *focused window's* listener only (`keyboard.rs:
   431-436`); a shell surface never receives a key today. That is the one
   new WM mechanism E4 needs, and `camellia_wm.cml` has said since E1 that
   "the focus stack a launcher needs is E4's design against this seam".
5. **The `overlay` band is empty.** E1 defined it (`background < bottom <
   windows < top < fullscreen < overlay`) and nothing occupies it: E5's
   toasts are popups. The launcher is its first surface, which is what the
   band is for -- above a fullscreen window, above every popup's parent.
6. **E3's two mechanisms carry over unchanged**: `SetShellSize` gives a
   surface its own size, and the E3 lesson that *off-screen is not hidden*
   (a surface one display-height down is still a hit target at `y = 1080`)
   decides that a hidden launcher is **detached**, not translated.
7. **The dock's `model::derive`, `click` and `app_id_from_url` are exactly
   the launcher's "activate if running, else launch" rule**, and they live
   in the dock binary. E4 moves what is shared into a crate (§7) rather than
   copying it.

---

## 1. Goals & Non-Goals

### Goals

- **The app library** (`camellia_settings/data/apps.ron`): every
  application, with `id`, `name`, `icon`, `url`, `keywords`, `hidden`, plus
  the desktop's `favorites`; served as `camellia.settings.Library` (watch)
  and `LibraryManager` (privileged set/reset), defaults under overrides.
  The dock reads its favourites from it; `Config.apps` and
  `Config.dock.favorites` are removed.
- **`camellia_launcher`**, its own component: a centred, opaque list of
  icon + name, a text field filtering by case-insensitive substring over
  name and keywords, keyboard navigation (Up/Down/Enter), click to launch.
  A running application is **activated** (its topmost window), the dock's
  rule; otherwise launched. The Settings application is listed and opened
  through G6's `OpenSettings`.
- **A toggled overlay shell surface** in the WM: `anchor: "center"`,
  `layer: "overlay"`, hidden (detached) until asked, shown by one verb from
  the dock, the panel or the `Mod+Enter` binding, dismissed by `Escape`,
  an outside press, or the launcher itself after launching. **Keys reach it
  while it is shown.**
- Configurable: `launcher` section (`enabled`, `width`, `height`,
  `background`, `border`, `radius`) and the `"launcher"` keybinding action,
  editable in the Settings application.
- Dock: the first button opens it; favourites from the library. Panel: the
  "Apps" row becomes "Launcher"; the hard-coded `APPS` list goes.

### Non-Goals

- **Fuzzy matching / ranking.** Substring only; the MPL pop-launcher matcher
  can sit behind `library::filter` later without changing anything else.
- Recent items, frequency ranking, calculator/command modes.
- **Package-metadata discovery** (v2 registry). The schema leaves the room.
- A second line of text per row, a grid layout, or categories.
- Writable favourites from the dock (A6 v2) -- but the write path now
  exists (`LibraryManager`), so it is one verb away.
- Multi-display.

---

## 2. Architecture & topology

```
camellia_settings ── Library.Watch ──▶ camellia_launcher (#shell)  ── ProposeElement ──▶ element_manager
       │                    │                 │  ▲
       │                    │                 │  │ WindowSelf.SetShellSize / WatchShellVisible
       │                    │                 │  │ WindowManager.WatchWindows / Activate /
       │                    │                 │  │   OpenSettings / SetShellSurfaceVisible(false)
       │                    ▼                 ▼  │
       └── Library.Watch ──▶ camellia_dock ──▶ camellia_wm ◀── keys (input3 interposer)
                                    │            ▲
        LibraryManager.Set ◀── camellia_settings_app (#privileged)
                                                 │ WindowManager.ToggleShellSurface("launcher")
                                    dock button, panel "Launcher" row
```

**The settings provider owns** the library document and its overrides.

**The WM owns** the launcher's surface: its centring and size, whether it is
attached, the fade, the dismissal rules, the keyboard grab while it is
shown, and the `"launcher"` binding.

**The launcher owns** what is listed (from the library), the filter, the
selection, and what a choice means (activate or launch), which it executes
with E0's verbs. It never learns *why* it was shown; it learns *that* it was
(`WatchShellVisible`), which is when it clears its query and focuses the
field.

### 2.1 Dataflow, by event

| Event | Path |
|---|---|
| `Mod+Enter` / dock button / panel row | WM `toggle_shell_surface("launcher")` — attach + fade in, or fade out + detach |
| Surface shown | WM → `WatchShellVisible` → launcher resets query, focuses the text field, scrolls to top |
| A key while shown | interposer: `Escape` → WM dismisses; everything else → forwarded to the launcher's listener (the shell keyboard grab) |
| A press outside the launcher's rect | router: target not the launcher → WM dismisses (the popup rule, applied to a toggled surface) |
| Enter / click on a row | launcher: running? `Activate(topmost)` : Settings? `OpenSettings` : `Launch(url)`; then `SetShellSurfaceVisible(false)` |
| Library edited (Settings app) | provider → `Library.Watch` → launcher and dock re-derive |

---

## 3. Protocol design

Within the budget: no new protocol, two new documents' worth of methods on
`camellia.settings`, three methods on `camellia.window`.

### 3.1 `camellia.settings` — the library

```fidl
type LibrarySnapshot = resource table {
    1: generation uint64;
    2: library fuchsia.mem.Buffer;   // RON text; schema is camellia_apps::Library
};

/// Unprivileged: to everything that lists or launches applications.
@discoverable
closed protocol Library {
    strict Watch() -> (LibrarySnapshot);
};

/// Privileged: the settings application (and, in A6 v2, the dock).
@discoverable
closed protocol LibraryManager {
    strict Set(resource struct { fragment fuchsia.mem.Buffer; }) -> () error SetError;
    strict Reset() -> ();
};
```

Same contract as `Config`/`ConfigManager` to the letter (hanging get, RON
fragment merge, lists replaced whole), served from `apps.ron` with
overrides in `/data/library.ron`. The provider still interprets nothing.

### 3.2 `camellia.window` — a toggled surface

```fidl
// WindowManager (privileged, #shell):
/// E4: show, hide or toggle a shell surface declared toggleable. Unknown
/// names and surfaces that are not toggleable are ignored with a warning.
strict SetShellSurfaceVisible(struct { name string:64; visible bool; }) -> ();
strict ToggleShellSurface(struct { name string:64; }) -> ();

// WindowSelf (unprivileged):
/// E4: whether the caller's shell surface is currently shown. Hanging get;
/// the first call answers at once. Rejected for a koid that is not a
/// toggleable shell surface.
strict WatchShellVisible(struct { view_ref_koid uint64; }) -> (struct { visible bool; });
```

Two verbs rather than one boolean-taking verb because the callers differ:
the dock and the panel *toggle* (a second press on the button closes it);
the launcher *hides itself* after launching and must not accidentally
re-show. Named by surface, not `ToggleLauncher`, because the mechanism is a
surface property (§5.2) and E6 wants it generic.

---

## 4. The app library

### 4.1 `camellia_settings/data/apps.ron`

```ron
(
    // E4: the application library. Fuchsia has no `.desktop` and
    // `element.Manager` cannot enumerate, so this is the one list of what
    // a user can start. `id` is the component URL's resource leaf -- what
    // the window manager reports as a window's `app_id` -- so a running
    // window and its entry meet on one key.
    apps: [
        (id: "cosmic_gallery_app", name: "Gallery",  icon: "applications-graphics",
         url: "fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm",
         keywords: ["widgets", "demo"]),
        (id: "cosmic_hello_app",   name: "Hello",    icon: "applications-engineering",
         url: "fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm",
         keywords: ["counter"]),
        (id: "cosmic_multi_window_app", name: "Windows", icon: "preferences-desktop",
         url: "fuchsia-pkg://fuchsia.com/cosmic_multi_window_app_pkg#meta/cosmic_multi_window_app.cm"),
        (id: "camellia_play",      name: "Play",     icon: "multimedia-video-player",
         url: "fuchsia-pkg://fuchsia.com/camellia_play#meta/camellia_play.cm",
         keywords: ["video", "media"]),
        (id: "hello_world_app",    name: "Counter",  icon: "accessories-calculator",
         url: "fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm"),
        // Launched by the window manager (G6), not by URL: `url` is the
        // verb, and the entry is listed in the launcher but never a
        // favourite target of `ProposeElement`.
        (id: "camellia_settings_app", name: "Settings", icon: "preferences-system",
         url: "camellia:settings", keywords: ["preferences", "theme"]),
    ],
    // The dock's favourites, in order, by id.
    favorites: ["cosmic_gallery_app", "cosmic_hello_app", "camellia_play"],
)
```

### 4.2 Entry schema (`camellia_apps::AppEntry`)

| Field | Type | Meaning |
|---|---|---|
| `id` | string | The URL's resource leaf. **Required, unique**; the library refuses a document with a duplicate (the provider serves it; the reader warns and keeps the first). |
| `name` | string | Shown everywhere. |
| `icon` | string | v1: a K1 icon name. Absent/unknown: the generic executable icon. |
| `url` | string | `fuchsia-pkg://…#meta/x.cm` for `ProposeElement`, or a `camellia:` verb (`camellia:settings` → `OpenSettings`). |
| `keywords` | [string] | Searched with the name. Default empty. |
| `hidden` | bool | Not listed in the launcher (a fixture, a stub). Default false. |

`favorites: [id]` beside `apps`. Unknown ids are skipped with a warning
(the dock's rule today, by URL).

### 4.3 Extension points, named now

- `icon` may later take `pkg:/data/icon.svg` (a path inside the app's own
  package, read through a routed directory), distinguished by the `/`.
- A v2 discovery pass may *append* entries found by convention; the
  document's `apps` stay authoritative for order and overrides.
- `url` verbs: `camellia:settings` is the first; a second (`camellia:lock`)
  costs one match arm in `camellia_apps::launch_kind`.

### 4.4 What leaves `Config`

`apps` and `dock.favorites` (E3, one day old) move out. `DockConfig` keeps
`enabled`, `position`, `autohide`, `icon_size`, `margin`, `radius`,
`background`, `border`. The Settings schema's `STRUCTURED` list drops
`dock.favorites`/`apps`; the packaged-config test's registry checks move to
a packaged-library test in `camellia_apps`.

---

## 5. The window manager half

### 5.1 `anchor: "center"` (`layout/shell.rs`)

A fifth `Anchor`. `anchored_rect` places a client-sized surface at the
centre of the **work area** (not the display: a launcher should not sit
under the panel), clamped to fit; `size`/`margin` ignored; it reserves no
strut and takes no part in corner ownership. Until `SetShellSize` arrives
the surface stays parked, as E3's does.

### 5.2 Toggleable surfaces

`ShellSurfaceSpec` gains `toggle: bool` (default false). A toggleable
surface starts **hidden**; its `ShellSurface` carries `shown: bool`.

- **Hidden = detached.** `shell_band_transforms()` and
  `shell_hit_windows()` both skip a hidden toggleable surface, so it is in
  neither the child order nor the hit list — E3 §12.6's rule as
  construction. Its component keeps running (one idle process, no presents;
  the pointer injector device is unregistered as it hides, B12a's rule).
- **Show:** attach (the next layout's reorder does it: `attach_order`
  includes it again), then fade in — a D1 `Opacity` tween on the surface's
  root transform, 120 ms, which is legal because the surface's transform has
  exactly one child (no group-opacity hazard). **Hide:** fade out, detach on
  the tween's `done` (the D2 completion shape: `complete_transition`'s
  cousin for a surface). A toggle mid-fade retargets.
- **Dismissal**, three rules in the existing places: `keyboard.rs` — an
  `Escape` press with a shown toggleable surface hides it, *after* the
  popup check (innermost transient first) and before grab mode;
  `handle_mouse_sample` — a press whose route is not that surface (and not
  a popup of it) hides it; the launcher itself — `SetShellSurfaceVisible
  (false)` after a launch.
- **One at a time** is not enforced; there is one toggleable surface.

### 5.3 The shell keyboard grab (`keyboard.rs`)

While a toggleable surface is shown, the forward target is **its**
listener, not the focused window's: `forward_target()` returns the surface's
koid first. The focused window keeps its focus (the WM's `model.focused()`
does not change; `WatchFocused` is not re-sent), so dismissing the launcher
returns typing to the window with no focus event at all — the grab is a
routing fact, not a focus change. Hotkeys are still matched first, so
`Mod+Enter` toggles it closed and `Mod+1` still switches workspaces from
inside the launcher (and hides it, since the surface is per-display, not
per-workspace — decision §8.6).

`WatchShellVisible` is the launcher's cue to focus its own text field; the
runtime's window-level `Focused` event is not used, because a shell surface
is never focused.

### 5.4 The verb and the binding

`toggle_shell_surface(name)` is one WM function with three callers: the
`WindowManager` verbs, and the new keybinding action `"launcher"` (packaged
`"Mod+Return": "launcher"`). The Settings Keyboard page gains a **Launcher**
slot in its fixed catalogue. `Mod+Enter` is free today.

### 5.5 Synthesised spec

Like the dock, from a `launcher` config section: `url: LAUNCHER_URL, name:
"launcher", anchor: "center", layer: "overlay", toggle: true, size: 0,
background: ""`. `enabled: false` launches nothing and the verbs warn.

---

## 6. The launcher half (`camellia_launcher`)

An ordinary libcosmic application with the shell flag block (E2 §9),
`bootstrap_as(ShellSurface)`.

- **Model** (`camellia_apps`, §7): `visible(library)` — entries not hidden,
  in document order; `filter(entries, query)` — case-insensitive substring
  over `name` and `keywords`, document order preserved (no scorer);
  `launch_kind(entry, windows)` → `Activate(id)` | `Launch(url)` |
  `OpenSettings`.
- **View**: a `text_input` (focused on show, cleared on show), a
  `scrollable` `column` of rows — 32 px icon, `text::body(name)` — one row
  height, selected row in the theme's `hover`/accent chip, `radius_m`
  outer container, **opaque** `background.base` (the popup surface style),
  border from the theme's divider; `launcher.background/border/radius`
  override them, `launcher.width/height` (560×640 logical) size it and are
  reported through `set_shell_size` once at start.
- **Keys**: Up/Down move the selection (wrapping), Enter activates it,
  typing goes to the field; `Escape` never arrives (the WM ate it).
- **After a choice**: `Request::SetShellSurfaceVisible("launcher", false)`.
- **Running-app awareness**: `WatchWindows` (E3's bridge), so Enter on a
  running app activates its topmost window exactly as the dock's click does.
- **Idle**: no subscription but the bridges; the list redraws on events only.

---

## 7. The shared crate: `camellia_apps`

A small host-testable library, the third after `camellia_fonts` and
`camellia_wallpapers`: the library document schema and parser
(`Library`, `AppEntry`, `parse`), `app_id_from_url`, `favorites(&library)`,
`filter`, `launch_kind`, and the `Library.Watch` pump in the shape of the
dock's `settings.rs` (worker + `events()` stream) so every reader has one
implementation. The dock's `model.rs` keeps the *dock* logic (items, tail
order, dots, menu) and takes its `AppEntry` and matching from the crate.
The Settings app reads it for its (future) favourites editor. `camellia_wm`
does **not** depend on it: the WM knows surfaces, not applications.

---

## 8. Decisions (2026-09-19, by the operator)

1. Library as a second settings document with `Library`/`LibraryManager`.
2. Entry schema per §4.2; Settings listed via a `camellia:settings` verb.
3. A toggled overlay shell surface, its own component — not a popup, not a
   window (Q3's reasoning: a popup's UI must live in its opener's process
   and gets no keys; a window gets chrome, a ring and a dock entry).
4. Keys forwarded while shown; `Mod+Enter` opens it, configurable.
5. Substring search, no fuzzy scorer.
6. Opaque list, one line per row.
7. Toggle on a second press; dismiss after launching; a running app is
   activated, not relaunched.
8. Dock's first button and the panel's "Launcher" row both toggle it.
9. *Assumed:* centred in the **work area**; a workspace switch dismisses it;
   hidden is detached; the fade is 120 ms; no single-instance flag in v1.

---

## 9. Performance & security

- **Hidden:** detached, no hit rect, no injector device, zero presents from
  both sides. Shown: one fade tween, then static until a key.
- **Filter:** allocates one `Vec` per keystroke over a list of tens of
  entries; not worth caching.
- **Manifest** (`camellia_launcher.cml`): Flatland/sysmem, fonts (optional),
  `WindowSelf`, `WindowManager` (`#shell` already), `camellia.settings.
  Library` + `Theme`, `fuchsia.element.Manager`, `fuchsia.ui.input3.
  Keyboard` (already offered to `#shell`), `/icons`. **Not** `LibraryManager`.
  `Library` must be newly offered to `#shell` (and `LibraryManager` to
  `#privileged`) in `camellia_wm.cml`, and both from the session to the WM —
  the only `.cml` change beyond the new component's own.
- The keyboard grab forwards to a component the WM launched into its own
  collection; an element can never be a toggleable surface, so no
  application can grab the keyboard through this seam.

---

## 10. Testing

- **Pure:** `camellia_apps` (parse, duplicate ids, verbs, favourites with
  unknown ids, filter cases: case-insensitive, keyword hit, empty query =
  all, hidden excluded; `launch_kind` over running/not/verb);
  `layout/shell.rs` (`center` placement in the work area, clamp, no strut,
  no corner ownership); WM keyboard (`forward_target` prefers a shown
  toggleable surface; `Escape` order popup → launcher → grab mode);
  a packaged-library test (every favourite an id, every icon in K1's list,
  ids unique and equal to the URL leaf).
- **B8:** a `launcher` scenario — shown via `WindowManager.ToggleShellSurface`
  from the harness (an E0 verb, no input needed) over a blank desktop; one
  crop of the top rows. Dismissal by `Escape`/outside press is hand-QA.
- **Hand QA:** the whole keyboard path, focus returning to the window after
  dismissal (type in the gallery, open, type, dismiss, type again), the
  dock button and the panel row toggling, activation vs launch.

---

## 11. Open items for the build

1. The row hover/selection chip: libcosmic `Button::AppletMenu` (what the
   menus use) vs a `container` with the accent at low alpha.
2. Whether `text_input` takes focus through `cosmic::widget::text_input::
   focus(id)` on Fuchsia without a real window focus event — the first
   thing to try on device.
3. `Mod+Enter` on FEMU: `Return` is modifier-less, so the chord should
   arrive (the AEMU caveat is host-owned chords only).

## 12. Follow-ons

- **A6 v2:** pin/unpin from the dock's menu = `LibraryManager.Set(favorites)`
  offered to `#shell`.
- **Registry v2:** package-metadata discovery appending to `apps`.
- **Fuzzy ranking** behind `camellia_apps::filter`.
- The Settings app's **Applications** page: favourites order, hidden flags.

---

## 13. Build and first FEMU pass (2026-09-19)

Built in the order §2 lays out: the library (FIDL, provider, `camellia_apps`),
the WM surface and keyboard seams, the component, then the dock, panel and
Settings changes, and a host tool the harness needed.

### 13.1 Deviations from the design, and why

1. **Hidden is parked, not detached.** §5.2 said a hidden toggleable surface
   is detached from the scene. On the first launch its view *never
   resolved*: Flatland links a viewport only when it is reachable from the
   root, so a detached surface's `ChildViewWatcher` stays silent forever and
   `set_shell_surface_visible` had nothing live to show. A hidden surface is
   therefore **attached, at opacity 0, parked at (-20000, -20000)**, and out
   of the hit list and the injector ledger by its `shown` flag. E3's lesson
   was about a rect that *started on the display's far edge*; a park two
   display-widths away is not that. The z-band cost is nil (it draws nothing
   at opacity 0) and the fade needs the transform attached anyway.
2. **The koid race, a fourth time.** `WatchShellVisible` arrives at
   bootstrap, before the view resolves, and the first version rejected it as
   "no toggleable surface" -- which closed the channel and left the launcher
   never learning it was shown. It now answers `false` for an unknown koid
   (a toggleable surface starts hidden) and is re-published when the view
   resolves, `WatchScale`'s reasoning.
3. **The binding is `Mod+Enter`, spelled `Enter`.** The Settings app's key
   catalogue has `Enter`, not `Return`; the WM's parser accepts both.
4. **`wm-ctl`** (`camellia_wm_ctl`): a host-driven `WindowManager` client in
   `settings-ctl`'s shape, run inside a shell surface's namespace with
   `ffx component explore --tools`. Written because nothing could show the
   launcher on FEMU otherwise; it also gives B8 its first way to send the
   verbs a button or a chord would (`show`/`hide`/`toggle <surface>`,
   `windows`, `activate`/`minimize`/`close <id>`, `workspace <n>`), which the
   roadmap's "no input can be synthesised" note has wanted since B8.
5. **`settings-ctl library set|reset|show`** joined `config`'s three verbs.

### 13.2 What is verified mechanically

- `camellia_apps`: 6 tests (the packaged `apps.ron` parses with no warnings,
  every icon in K1's list, ids unique and equal to the URL leaf; duplicates,
  bad ids and unknown favourites reported; `visible`; `filter` over case,
  keywords, order and the empty query; `launch_kind` for running, not
  running, the Settings verb -- including a *running* Settings window being
  activated -- and an unknown verb).
- WM: `center` placement in the work area with clamp and the empty
  unreported rect; no strut and no corner ownership; a `toggle` edit is a
  `Reconfigure`; the packaged `launcher` section agrees with the code
  defaults and synthesises a centred, overlay, toggleable, unpainted
  surface; `Mod+Enter` is bound. The dock's model now takes the library's
  `AppEntry` and favourites by id (10 tests updated). The panel's menu
  tests pin the Launcher row and the vanished Apps page; the Settings
  app's bijection test covers the `launcher` rows and the Launcher binding.
- **B8:** a `launcher` scenario, shown with `wm-ctl show launcher` and
  hidden again in teardown -- the field, the first rows, the selection chip,
  the surface's corner and border in one 576x220 crop. The `dock` golden
  was recaptured (its favourites now come from the library: Gallery, Hello,
  Play). **Seven scenarios, thirteen crops, `worst=0`.**

### 13.3 The FEMU pass, by verb

`wm-ctl toggle launcher` from the dock's namespace: `E4: showing launcher`,
the surface fades in centred in the work area (680, 220 at scale 1.0 --
under the packaged 1.35 it is 756x864) with the packaged library's six
rows, the first selected, Settings listed; the search field draws with the
accent focus ring and a caret, so `text_input::focus` took (open item
§11.2 answered) without any window focus event. `toggle` again: `hiding
launcher` then `launcher parked` 300 ms later, the fade landing. The dock,
after its manifest gained `camellia.settings.Library`, shows the library's
favourites; the panel's system menu shows **Launcher** where Apps was.

### 13.4 What needs a hand

The keyboard path end to end: `Mod+Enter` (§11.3: `Enter` is modifier-less,
so the chord should arrive on FEMU), typing filtering the list, Up/Down
wrapping, Enter launching and the launcher hiding, `Escape` hiding it, a
press outside hiding it, a workspace switch hiding it, and -- the seam's
whole point -- typing landing back in the window you were in after a
dismissal with no focus event. Then: the dock's first button and the
panel's row toggling it, and a running app being activated rather than
relaunched.

### 13.5 The operator's hand pass (2026-09-19)

Everything in §13.4 worked -- `Mod+Enter`, the dock button and the panel
row show it; `Escape` and an outside press dismiss it; typing filters;
a click launches or raises -- with one defect: **Enter launched two
instances.** The search field's `on_submit` and the window-level key
listener both mapped Enter to `Submit`, 0.2 ms apart. The listener is the
one path now (it works whether or not the field has focus), and `choose`
is latched until the next show, so no route can choose twice. The default
size also came down to 480x520 (it reached the dock at the packaged scale).

---

## 14. Popup autosizing, the Fuchsia-native way (2026-09-19)

The panel's menu and the dock's menu were sized by arithmetic -- fixed row
heights summed from the row list (E5's `card_height` pattern). Exact only
while every row's height is known and the arithmetic mirrors the view; it
had already broken once (a divider counted as a row) and cannot see a font
size, a scale factor or a wrapped label. The operator asked for the native
design. This is it, and it is not new machinery.

**What libcosmic already has.** `widget::autosize` lays its content out
with its own limits and, on a `RequestResize` event, asks the runtime for a
window of exactly the measured size (`clipboard.request_logical_window_
size`). The iced winit runtime drains that request every update, and when
it differs from the window's size calls `Window::request_surface_size` --
on Wayland an `xdg_popup` reposition/configure round trip. Every
cosmic-applet menu is wrapped in it; that is why a COSMIC menu is as tall as
its items. Two seams were Fuchsia-dead: the event is pushed only under
`cfg(wayland_platform)`, and `winit-fuchsia`'s `request_surface_size`
recorded the size and returned `None` ("the compositor owns sizing",
written before popups existed).

**What closes them** -- four edits, three of them a few lines:

1. `autosize.rs` (fork): under `cfg(target_os = "fuchsia")`, request the
   measured size on every `RedrawRequested`. Idle-cheap and loop-free: the
   runtime does nothing when the request equals the window's size.
2. The tree's `Cargo.toml` enables libcosmic's `autosize` feature (it rode
   in with `surface-message`, which A8 dropped). `fx update-rustc-third-party`
   regenerated exactly one line in `BUILD.gn` -- `--cfg=feature="autosize"`
   -- the `lilt` result; `cargo-toml.patch` re-blessed. Upstream's own
   feature gate, so upstream code written against it ports as is. (A
   `cfg(target_os = "fuchsia")` in `widget/mod.rs` was tried first and
   reverted for exactly that reason.)
3. `winit-fuchsia` (fork): `request_surface_size` forwards the **logical**
   size through a new `FuchsiaCallbacks::request_size` and records nothing
   -- a size the window manager has not granted must not be reported as the
   window's, or the next request would compare equal and never go out.
4. The runtime: `Message::RequestSize` reaches the window's loop; for a
   **popup** it becomes `popup::resize`, which re-sends the popup's last
   positioner (now kept per koid, logical) with only the size changed --
   `Popup.Reposition`, E5's verb, used as the xdg configure. A toplevel's
   request is ignored: the window manager sizes windows from its own policy
   and a shell surface from `SetShellSize`.

**A gap the first hand pass found:** iced drains the request only in the
`AboutToWait` arm, and only for a window with pending events -- on Wayland
the `RequestResize` event is pushed in that same arm, so the two always
coincide; on Fuchsia the request filed on the redraw could sit until the
next pointer motion. `iced/winit/src/lib.rs` now drains it on the redraw
that produced it, under `cfg(target_os = "fuchsia")`. Proven end to end by
verb: a toast opened at 513x143 (`card_height`'s estimate) and
`autosizes to 378x104`; the second request equalled the last and was
ignored. E5's cards are wrapped as well, and the `toast` golden recaptured.

**Option C, as decided:** the arithmetic stays as the size a popup *opens*
at, so the first frame is usually right and the fade-in (which the window
manager starts only after the client's first present) rarely shows a
reposition; `autosize` is the truth from the first redraw on. The dock's
menu, its hover label (both axes -- a CJK or long name is now exactly as
wide as its text) and the panel's menu are wrapped; a `max_height` cap
keeps a long page scrolling rather than growing past the display, and the
menus keep `auto_width(false)` so the popup's width is the positioner's.
E5's cards are wrapped too, with `card_height` as their opening size.

**Trade-offs on the record.** A reposition is one round trip and one extra
layout; on FEMU's ~11 Hz signal a wrong opening guess shows as one frame at
the old size. The upstream runtime's loop `FIXME` is guarded twice: iced
compares against the current window size, and `popup::resize` against the
last *requested* size, so a device rounding that lands a pixel off cannot
oscillate. What this does not cover: a popup whose content is `Length::Fill`
in the autosized axis (it would measure as infinite) -- content inside
`autosize` must be `Shrink` there, which the three wrapped views are.

---

## 15. The libcosmic-shaped popup API (2026-09-19)

Recorded in the popup design document, `a8_multi_window_popups_applets.md`
§26: `winit_fuchsia_runtime::popup::{get_popup, destroy_popup,
PopupSettings}` give an application the Wayland call shape (`Id::unique()`
-> `get_popup(settings)` -> `view_window(id)` -> `destroy_popup(id)`), the
panel's menu and the dock's menu and label are written that way, and the
autosize request is ceiled so a fractional content height never leaves a
scrollbar.
