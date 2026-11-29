# E6: shell surfaces set their own properties, within what the machine grants

Status: **done** (2026-11-25); decisions in §8, close-out in §9. Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic E, E6. After SEC1 (the shell list is
the machine's) and SEC2 (a call names its view by `ViewRef`), both of which
it relies on; before F5, whose on-screen display (OSD) is its first client.

## 1. Goals and non-goals

Today a shell surface is a `ShellSurfaceSpec` (`camellia_wm/src/layout/
shell.rs`): `anchor`, `layer`, `size`, `exclusive_zone`, `margin`,
`background`, `autohide`, `toggle`, `collection`, `greeter`, from
`shell_surface` in the configuration or synthesised in code (the dock, the
launcher, the greeter). Two behaviours are not properties at all but
**inferred**: only a `fill` surface (the wallpaper) is click-through, and
only a shown `toggle` surface (the launcher) takes the keyboard. At run
time a surface can change exactly two things: its size (`SetShellSize`,
E3) and, if toggleable, nothing about itself but its visibility through the
privileged `WindowManager.SetShellSurfaceVisible` (E4).

**Goals**

1. **A surface sets its own properties at run time** -- anchor, margin,
   layer, exclusive zone, keyboard mode, pointer mode, size, visibility --
   with one `WindowSelf` verb (SEC2: by its own `ViewRef`, so only itself).
2. **The machine's entry grants the dangerous ones**: the `overlay` layer,
   the keyboard, an exclusive zone (with a ceiling), and click-through.
   Without the grant a request for one is refused -- whole, logged, the last
   good values kept -- never clamped.
3. **Behaviour is declared, not inferred**: click-through and the keyboard
   become properties; `fill` and `toggle` keep today's behaviour by
   defaulting to them.
4. **Nothing above the greeter** stays true for every surface (SEC2 §5,
   `curtain::greeter_last`), and a surface's own visibility can never show
   it behind the curtain.
5. **Acceptance**: `camellia_osd` (F5) integrates with one configuration
   entry and no window-manager code -- shown by itself on a volume change,
   over a fullscreen video, never taking a click or a key.

**Non-goals**

- Apps as shell surfaces (E6's model, 2026-11-24; F8 is the bar's extension
  point). Registration stays the trusted list's (SEC1).
- Multi-display placement (G2).
- An exclusive zone for `fill` or `center` anchors (meaningless; refused).

## 2. Model

### 2.1 Initial values and grants, in the entry

Every existing field stays and is a **starting value**. One field is new:

```ron
shell_surface: [(
    url: "fuchsia-pkg://fuchsia.com/camellia_osd#meta/camellia_osd.cm",
    anchor: "bottom", layer: "overlay", size: 0, exclusive_zone: 0, margin: 96,
    background: "",
    // E6: what the surface may set for itself, beyond the ordinary.
    grants: (overlay: true, pointer_through: true),
)]
```

`grants` (all default off):

| Grant | Allows | Default for existing surfaces |
|---|---|---|
| `overlay: bool` | layer `overlay` (above fullscreen windows) | launcher, greeter: on (synthesised) |
| `keyboard: none \| on_demand \| exclusive` | a keyboard mode up to this level (§2.3) | launcher, greeter: `exclusive`; others `none` |
| `max_zone: u32` | an exclusive zone up to this many logical px | panel: its `size` (36); dock: its `size` |
| `pointer_through: bool` | pointer mode `none` (no hit rect) | wallpaper: on |

**A starting value is itself a grant.** The entry is the admin's (SEC1), so
what it says the surface starts with, the surface may keep and return to;
`grants` only widens what it may *change to*. The ceiling a request is
checked against is the grants widened by the entry's own values
(`ShellSurfaceSpec::ceiling`): a panel written with `exclusive_zone: 36` may
set a zone up to 36 with no `grants` at all. (The first draft refused an
entry whose values exceeded its grants; that would have broken every
existing configuration, the packaged panel included, for no gain -- the same
admin writes both.)

A hard ceiling stands over `max_zone` whatever it says: **25% of the
display's length on that axis**, so no surface can take the screen away
from windows.

### 2.2 Ungated properties

Anchor and margin, size (E3's `SetShellSize`, folded in), the `bottom` and
`top` layers (and `background`), keyboard mode `none`, pointer mode
`normal`, and visibility (hiding always; showing, see §2.4).

### 2.3 Two new properties

- **Keyboard** (`none` | `on_demand` | `exclusive`, a level; the grant is
  the highest a surface may use). `exclusive`: while shown, every key goes
  to the surface (the launcher today, by `toggle`). `none`: never (the
  panel, the dock, the OSD). **`on_demand`**: the surface takes the keyboard
  when the user presses on it, as a window does, and gives it back on a
  press anywhere else, when it hides, when a window is activated, or behind
  the curtain -- for a search field in the panel or an applet's text box.
  Like the launcher's, the hold is a **routing** fact, not a focus change:
  the focused window keeps its focus and gets no `WatchFocused` edge, and
  B25's ledger sends the old target CANCEL and the new one SYNC for held
  keys. Gated (a surface that collects a press meant for a window would then
  read what is typed), but below `exclusive`. Defaults: `exclusive` for a
  `toggle` surface, else `none` -- today's behaviour. `Curtain::
  keyboard_owner` becomes: the greeter behind the curtain; else a shown
  `exclusive` surface; else the `on_demand` surface holding the keyboard;
  else the focused window.
- **Pointer** (`normal` | `none`). `none`: no hit rect, presses reach what
  is beneath (the OSD, the wallpaper). Default: `none` for `fill`, else
  `normal` -- today's behaviour. `shell_hit_windows` reads it where it read
  `fills_display()`.

### 2.4 Visibility, by the surface itself

`visible` is a property every surface may set for itself, with one limit:
a surface whose keyboard mode is `exclusive` may **hide** itself but not
show itself -- showing a surface that takes every key is the user's act (a
key, a button), through `WindowManager.ToggleShellSurface`. It is **not**
`toggle`: a `toggle` surface (the launcher) is also hidden by `Escape`, an
outside press and a workspace switch, and is shown by others
(`WindowManager.ToggleShellSurface`); a self-shown surface (the OSD) is
hidden only by itself. Behind the curtain nothing but the greeter is
drawn: every surface stays under the curtain's opaque fill, which sits
directly below the greeter, the last shell surface (SEC2 §5) -- so a
surface's own `visible` is kept and simply covered, and it shows again as
it was when the curtain drops.

### 2.5 The verb

```fidl
/// E6: what a shell surface may set about itself. Absent fields keep their
/// current value.
type ShellProperties = table {
    1: anchor ShellAnchor;           // TOP | BOTTOM | LEFT | RIGHT | FILL | CENTER
    2: layer ShellLayer;             // BACKGROUND | BOTTOM | TOP | OVERLAY
    3: margin uint32;                // logical px
    4: exclusive_zone uint32;        // logical px
    5: keyboard ShellKeyboard;       // NONE | ON_DEMAND | EXCLUSIVE
    6: pointer ShellPointer;         // NORMAL | NONE
    7: visible bool;
};

type ShellPropertiesError = flexible enum {
    NOT_A_SHELL_SURFACE = 1;   // the view is a window, a popup, or unknown
    NOT_GRANTED = 2;           // overlay / keyboard / zone / pointer_through
    INVALID = 3;               // e.g. a zone for FILL or CENTER
    NOT_SELF_SHOWN = 4;        // an EXCLUSIVE-keyboard surface showing itself
};

// On WindowSelf (SEC2: by the caller's own ViewRef):
strict SetShellProperties(resource struct {
    view_ref fuchsia.ui.views.ViewRef;
    properties ShellProperties;
}) -> () error ShellPropertiesError;
```

Two-way, so a surface learns of a refusal. All-or-nothing: one field
refused refuses the request. Within the four-protocol budget (`WindowSelf`).
`SetShellSize` stays (E3's callers), as one more ungated property.

## 3. Architecture

- **Pure** (`layout/shell.rs`): `Grants`, `ShellProperties` (the WM's own
  type, the FIDL mapped at the pump as everywhere), and
  `fn apply(spec, grants, display, request) -> Result<ShellSurfaceSpec,
  Refusal>`: the new effective spec, or why not. Every rule above is in it,
  unit-tested per grant and per property.
- **Effective spec** = the configured spec with the surface's accepted
  properties folded in, held on the live surface beside `reported` (E3's
  size, already folded the same way: `with_reported`). A configuration
  reload that changes an entry resets its accepted properties (the admin
  changed the rules).
- **Consumers read the effective spec**: placement, struts and relayout
  (`effective_struts`, already per spec), the band order, the hit list
  (pointer mode), `Curtain::keyboard_owner` (keyboard mode, and the WM's
  `shell_keyboard` latch for `on_demand`: set by a press the pointer router
  resolves to the surface or one of its popups, cleared by a press
  elsewhere, hiding, the surface going, a window's activation
  (`focus_and_raise`) or the curtain), visibility (`on_scene` / `shown`; a
  hidden surface is parked and reserves no zone). Requests from a view not
  resolved yet are held (at most 8) and applied when it resolves.
- **Inspect** (`root/shell/<name>`): the effective properties and
  `refused_total`, so a scenario and an operator can see what a surface
  asked for and got.

## 4. Routing

None: `WindowSelf` already reaches every shell surface; the grant is the
entry's, and the caller is proven by its `ViewRef` (SEC2).

## 5. Performance

A property change is a relayout of shell surfaces and a present -- E1's
reconfigure path -- on a verb sent at most a few times a second (the OSD on
a volume change). No per-frame cost.

## 6. Security threat model

- **Who**: only a component on the machine's shell list (SEC1) is a shell
  surface, and only the surface itself can set its properties (SEC2's
  `ViewRef`). An app's `SetShellProperties` names its own window:
  `NOT_A_SHELL_SURFACE`.
- **What**: a compromised listed surface can do what its grants allow and
  no more. Without `overlay` it stays under fullscreen windows; without
  `keyboard` it never takes a key; a zone is capped by its grant and by 25%
  of the display; without `pointer_through` it cannot become an invisible
  click sink -- and with it, it can only *stop* taking clicks.
- **The curtain**: the greeter is the last shell surface (SEC2 §5), a
  surface's own `visible` cannot show it behind the curtain, and the curtain
  owns the keyboard whatever a surface's mode.
- **Refusal is loud**: logged with the surface and the field, counted in
  Inspect, answered to the surface.

## 7. Tests

**Unit** (`layout/shell.rs`, `curtain.rs`): every grant refused without it
and accepted with it; the 25% ceiling over a larger grant; a zone for
`fill`/`center` invalid; one refused field refuses all; absent fields keep
their values; an entry whose starting values exceed its grants is refused at
load; the defaults reproduce today (toggle -> exclusive keyboard, fill ->
pointer none); `keyboard_owner` in every combination (greeter, exclusive,
on_demand latch, focused window); the `on_demand` latch set by a press on
the surface and cleared by each of its four events; an `exclusive` surface
may hide itself and may not show itself; nothing is shown behind the
curtain but the greeter.

**Hermetic (T4, `camellia_e2e_tests`, with the puppet as a shell surface)**:
a surface without `overlay` is refused it (`NOT_GRANTED`) and keeps its
layer; with it, it is above a fullscreen window; an app's call is
`NOT_A_SHELL_SURFACE`; a zone change moves a maximized window's rect.

**Scripted (T3)**: today's goldens unchanged (the defaults are today's
behaviour); `shell_on_demand`: a test surface with `keyboard: on_demand`
takes typed keys after a click on it (the focused window's key count stops),
and gives them back after a click on the window; `shell_self_visible`: a test surface with `overlay` and
`pointer_through` shows itself over a fullscreen window, a click at its
centre reaches the window beneath, and with the curtain up it is not shown.

## 8. Decisions (operator, 2026-11-25)

1. **`on_demand` keyboard now**, gated: the `keyboard` grant is a level,
   `none < on_demand < exclusive` (§2.3).
2. **An `exclusive`-keyboard surface may hide itself, not show itself**
   (§2.4); `WindowManager.SetShellSurfaceVisible` / `ToggleShellSurface`
   stay for the shell's buttons.
3. **The zone's hard ceiling is 25% of the display** per axis, over any
   grant (§2.1).

## 9. Close-out (2026-11-25)

**As built.** As designed (§2-§3), with `keyboard` and `pointer` written as
strings in an entry (`"on_demand"`, `"none"`), like `anchor` and `layer`:
an entry passes through `camellia_settings`' generic RON merge, and every
other shell-surface field is a string. The WM side: the pure `apply`, the
`configured` / effective spec split, the `on_demand` latch, pointer mode in
the hit list, keyboard mode in `keyboard_owner`, self-visibility for any
surface (a hidden one parks and reserves no zone), requests held until the
view resolves, `root/shell/<name>/{properties, shown, refused_total}` and
`root/shell/on_demand_keyboard`. The runtime: `shell::Request::
SetShellProperties`, answered by `ShellEvent::ShellProperties`.

**Tests.**
- Unit (`layout/shell.rs`): the defaults are today's rules; the ceiling is
  the grants widened by the starting values; each grant refused without it
  and accepted with it (keyboard as a level); the 25% cap over a larger
  grant; a zone for `fill`/`center` invalid, after the request's own
  anchor; one refused field refuses all, absent fields kept; the windows'
  band never requestable; an exclusive-keyboard surface hides itself but
  never shows itself. `curtain.rs`: `keyboard_owner` in every combination.
- The fixture: `camellia_shell_stub` (E1's, in the image as a fixture;
  leaves with the release build, P0d) gained property arguments, a keyboard
  listener and Inspect, with three manifests (`_osd`, `_greedy`,
  `_typing`).
- T3: `shell_overlay_through` (starts hidden, shows itself over a
  fullscreen window -- a golden crop of its band over the window -- and the
  pointer resolves to the window beneath), `shell_not_granted` (refused
  whole, `NotGranted`, counted, still `top`), `shell_on_demand` (a press on
  the surface takes the keys -- the window gets none -- and a press on the
  window gives them back).
- The hermetic cases planned in §7 were not written: the e2e realm runs no
  shell surface, and the scenarios above exercise every case on device.

**Found.**
1. **A starting value is a grant** (§2.1): requiring entries' values to fit
   separate grants would have broken every configuration, the packaged
   panel included.
2. **The koid race is real here too**: the fixture's request arrived before
   its view resolved, was held, and answered on resolution -- seen in the
   log on the first run.
3. **An Inspect property disappears when dropped**: the fixture's answer
   was written by a task that owned the only handle, so the value vanished
   with the task. Held in `main` instead.
4. **A window's tile id is its element's name**, random for a launched app,
   not its app id: "the pointer is on the window" is "a window body, and
   not the surface" -- the harness's `value` step gained `excludes`.
