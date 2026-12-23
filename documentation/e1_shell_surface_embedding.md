# E1 — Shell-surface embedding + struts

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic E, **E1** — the WM learns its
second view class (anchored shell overlays with exclusive zones), replacing
COSMIC's wlr-layer-shell. Depends: A2, A4 (done), A7 (bands — done).
First consumer: E2 (`camellia_panel`). v1 is **config-driven** (well-known
URLs from TOML); dynamic registration is E6.

## 1. Goals & Non-Goals

**Goals**

- The WM launches and embeds a configured set of shell components, each as
  a Flatland viewport **anchored** to a screen edge in a **non-App layer
  band** (A7's `Background/Bottom/Top/Overlay` — the bands exist and are
  tested; E1 is what finally puts real surfaces in them).
- Each surface's **exclusive zone (strut)** shrinks the work area; strut
  changes (config reload) recalc the work area and push relayout —
  floating windows clamp, maximize/snap rects follow (`root_rect()` at
  wm.rs:1688 already derives the work area from `config.struts`; E1
  generalizes its input from static TOML numbers to
  TOML ∪ shell-surface zones).
- Crash containment: a shell surface dying never affects the WM; it is
  relaunched with backoff.

**Non-Goals**

- No FIDL (v1): anchoring/struts come from `camellia.toml`; E6 promotes
  them to `camellia.window` registration. No applet sub-embedding (F1 —
  that is the *panel's* job, recursive Flatland, no WM involvement). No
  keyboard-interactivity policy beyond §3.3's minimum (launcher focus is
  E4's design).

## 2. Architecture

```
camellia.toml:
  [[shell_surface]]
  url    = "fuchsia-pkg://fuchsia.com/camellia_panel_pkg#meta/camellia_panel.cm"
  anchor = "top"            # top|bottom|left|right
  layer  = "top"            # A7 band; parse() exists (stacking.rs, verified)
  size   = 32               # px, the anchored dimension
  exclusive_zone = 32       # strut contribution; 0 = overlay w/o reserve
  margin = 0

WM startup (and on config reload — diff-driven):
  for each shell_surface:
    launch via fuchsia.element.Manager? NO — shell surfaces are not
    elements (elements are app windows, routed differently). The WM
    launches them as CHILD COMPONENTS: a `shell` collection in
    camellia_wm.cml; create_child + open its ViewProvider (the same
    CreateView2 flow the WM already runs for its own view bring-up,
    flatland.rs precedent) → viewport in the configured band.
  ShellSurface record: { url, anchor, band, viewport, strut, state }

Geometry: anchored_rect(display, anchor, size, margin) — full display
width/height along the edge (v1: edge-spanning; centered/floating shell
surfaces can wait). Sized parent-authoritatively like any child
(ViewportProperties.logical_size; the surface component renders to
GetLayout like every Camellia client — no new client contract).

Struts: effective_struts = toml_struts ⊕ Σ shell exclusive_zones (per
edge, max not sum where surfaces share an edge — decided: MAX, matching
layer-shell semantics for same-edge overlap). root_rect() reads
effective_struts; every existing consumer (A6 state rects, A2 clamps,
cascade) follows automatically — verified they all route through
work_area/root_rect.

Crash/exit: the collection's child dies → WM observes (component events /
channel closure on the surface's exposed dir) → clear its strut +
viewport, relayout, relaunch with exponential backoff (cap ~30 s, reset
after 60 s healthy). The WM never awaits a shell surface synchronously.
```

### 3.3 Input & focus (v1 minimum)

Shell surfaces receive pointer input natively (they are the top hit in
their band — no WM interposing needed, same routing that makes app-body
clicks invisible to the WM works *for* us here). Keyboard: shell surfaces
register listeners via the same interposed `fuchsia.ui.input3.Keyboard`
route as elements; the WM's focus policy is unchanged in v1 (WM root holds
focus; panel/clock never need keys). The focus-stack work (launcher takes
keys, Esc returns) is E4's design against this seam.

## 3. API & Protocol design

No FIDL. Manifest work (all in-repo): `camellia_wm.cml` gains a `shell`
collection + the capabilities shell children need offered into it
(Flatland, fonts, `WindowManager` from E0 — the privileged protocol is
offered *here*, to the shell collection, satisfying E0's routing split
naturally because shell surfaces are WM children, not session `#elements`);
`camellia_session.cml` routes the parent capabilities the collection
forwards. This placement decision — **shell surfaces live in a WM-owned
collection, elements stay session-owned** — is the load-bearing one: it
makes the E0 privilege boundary a component-topology fact.

## 4. Performance Impact Assessment

- Steady state: shell surfaces are ordinary Flatland children — zero WM
  per-frame cost (they present on their own credits like any client).
- Strut recalc + relayout: only on config change / surface lifecycle —
  rides the existing relayout path (one B4-coalesced present).
- Each surface is its own process (isolation cost = one component per
  surface; the panel-hosts-applets recursion keeps applet count out of the
  WM entirely).

## 5. Security Threat Model & Sandboxing

- Shell children get exactly the §3 offered set — notably `WindowManager`
  (privileged) reaches only this collection; a compromised *app* cannot
  reach it (topology), and a compromised *shell surface* can control
  windows but not read their content (E0's threat note) nor escape its
  sandbox.
- URLs come from TOML in `/data` — same trust as the WM's own config
  (already the keybinding/launch-target trust level, A4); no runtime
  registration in v1 means no confused-deputy registration path until E6
  designs one.

## 6. Automated testing instructions

Unit (`--test-filter shell_surface` — pure model, no components):

1. `anchored_rect`: table over (anchor × size × margin × display) incl.
   degenerate sizes; edge-spanning invariants (top/bottom full-width,
   left/right full-height minus opposing struts — decide and pin corner
   ownership: top/bottom win corners, layer-shell convention).
2. `effective_struts`: TOML ⊕ zones with per-edge MAX; zone 0 reserves
   nothing; removal restores; A6 composition — maximized rect tracks strut
   changes (extends states.rs tests, which already exercise strut offsets
   at :194).
3. Config diff: reload adds/removes/re-anchors surfaces minimally (no
   relaunch of unchanged surfaces — the A4 live-reload contract).
4. Backoff model: crash storm → capped backoff, healthy-reset; strut
   cleared during downtime (pure state machine test).
5. Band placement: a `top`-band surface sorts above all App windows in the
   arrangement (extends A7's stacking tests with a real non-App entry —
   the test A7 explicitly deferred to E1).

Integration (component framework, `fx test` realm-builder style if
available; else FEMU): launch the WM with a **stub shell surface** (tiny
test component rendering a solid color — reused as B8's shell fixture):
appears anchored, strut applied.

On-FEMU QA: stub surface anchored top; `Mod+Up` maximize respects the
strut; edit exclusive_zone in `/data/camellia.toml` → work area + existing
maximized window re-layout live; kill the stub (`ffx component destroy`) →
windows reclaim the strut, surface relaunches, WM logs clean (A5-grade);
A7 checklist step 8 now verifiable end-to-end (shell never occluded).

---

## 7. Build design (2026-08-29)

The plan above survives contact almost intact. Three things in it are wrong or
underspecified, and this section records what was built instead.

### 7.1 What §3.3 gets wrong: input is not "native" any more

> "Shell surfaces receive pointer input natively (they are the top hit in their
> band — no WM interposing needed)."

That was true when E1 was designed and **G4 (2026-08-22) made it false**. The
window manager now publishes an **infinite Scenic hit region** and is the top
hit everywhere, precisely so it can hover-classify and raise before a client
sees a click; every sample that belongs to a client is re-injected through
`fuchsia.ui.pointerinjector` with `EXCLUSIVE_TARGET`. A surface the router has
never heard of therefore receives **nothing at all** — not "its own events",
nothing.

So E1 teaches the router about shell surfaces. It is a small change because
G4's routing is already keyed on a `TileId` and a `ViewRef`, both of which a
shell surface has:

- `hit_windows()` prepends the live shell surfaces as `HitWindow`s with
  `WindowMode::Tiled` and `DecorationMode::None`. That combination is exactly
  "no WM-owned pixels anywhere in this rect": `control_at` finds nothing in an
  empty title strip, the resize bands are floating-only, and `move_band` is 0
  for `None` — so `classify_window` can only answer `Body`, which is the one
  answer that re-injects. **No new branch in `hover.rs`**, and that is the
  test: a shell surface is a rectangle the WM owns no pixels of, which is
  already a case the hit classifier has.
- Prepended, not appended, so a shell surface wins an overlap with an app
  window. This is the hit-test twin of A7's band ordering and has to be stated
  separately, because `windows_for_hit` sorts by the *App*-band z-order and
  knows nothing about bands.
- The injector's `ViewRef` lookup and its live-device set gain the shell
  surfaces, or their devices would be torn down on the next layout pass.
- `focus_and_raise` is refused for a shell-surface id. A press on a panel must
  reach the panel, but it must not restack anything and must not move keyboard
  focus: shell surfaces are not in the window model, and A7's guarantee is that
  raising cannot lift anything past a band.

**Keyboard stays as §3.3 describes it** — the WM holds focus and forwards to the
focused *window*, so a shell surface gets no keys. That is right for a panel and
a clock, and E4's launcher is where the focus stack gets designed.

### 7.2 Shell surfaces are not windows, and not in a workspace

They live in their own `HashMap<TileId, ShellSurface>` on the WM, **not** in
`self.tiles` and **not** in a `Workspace`. Three consequences, all wanted:

1. A panel is on **every** workspace. `Workspace` is per-workspace by
   construction, so a surface placed in one would vanish on `Mod+2`.
2. E0's `WatchWindows` snapshot enumerates `self.tiles`, so a dock does not see
   the panel as a window to list. Nothing had to be filtered.
3. None of the window machinery applies to them: no chrome tile, no ring, no
   shadow, no C5a frame, no MRU slot, no persisted geometry, no A6 state. A
   shell surface is one Flatland transform with one viewport under it.

The id is `TileId("shell:<name>")` so the injector, the hover tracker and the
logs can carry one id type without a second enum, and a shell id is greppable
and unmistakable in a trace.

**Z-order** is the one place the two classes meet. `layout_tiles`'s reorder
block already rebuilds the child order of `viewports_transform` whenever
anything can differ from insertion order; it now emits
`[Background/Bottom shell] ++ [window frames, in placement order] ++
[Top/Overlay shell]`, each shell group sorted by `Layer::rank`. Every window is
in the App band (nothing calls `set_layer` on one), so this *is* A7's global
band order — and it is applied without giving shell surfaces a `Placement`, a
`Workspace` entry, or a synthetic window. `needs_reorder` gains
"…or a shell surface exists".

### 7.3 Struts: MAX per edge, and only from a **running** surface

`root_rect()` reads `effective_struts()` instead of `config.struts`:

```
effective_struts = per edge: max(toml strut, max over live surfaces on that
                                 edge of (margin + exclusive_zone))
```

MAX rather than sum, matching layer-shell's same-edge overlap semantics
(§2), and `exclusive_zone = 0` contributes nothing — that is the "overlay
without reserve" case. **Only surfaces the WM currently has a live view for
contribute**: a crashed surface's strut is released the moment its
`ChildViewWatcher` channel closes, so the desktop reclaims the space during the
downtime instead of reserving a gap in front of nothing (§6.4's requirement,
expressed as a filter rather than as a state machine step).

Every existing consumer follows for free, because they all route through
`root_rect()`: A6's maximize and snap rects, A2's floating clamp, the cascade
placement, and the BSP root. `display_rect()` is untouched — fullscreen still
ignores struts, which is what makes a fullscreen video cover a panel.

**Corner ownership: top and bottom win.** `place_all` is two passes — pass one
accumulates the geometric extent (`margin + size`, not the exclusive zone) of
every top- and bottom-anchored surface; pass two places everything, giving
top/bottom the full display width and left/right the height *between* those
reservations. Using the geometric extent rather than the zone is deliberate: a
zero-zone top overlay still occupies pixels a left bar must not draw under.

### 7.4 Launching: a WM-owned collection, and why that is the load-bearing bit

`camellia_wm.cml` gains a `shell` collection and `fuchsia.component.Realm` from
`framework`. Launching is `CreateChild` → `OpenExposedDir` →
`fuchsia.ui.app.ViewProvider.CreateView2`, with the WM minting the token pair
(the same `ViewCreationTokenPair` path E0's `CreateToplevel` already uses) and
creating the viewport from the parent half.

This means **a shell surface needs no new client contract**: it hosts
`ViewProvider` and answers `CreateView2`, which is what every Camellia client
already does (`winit_fuchsia_runtime`, `iced_fuchsia`, `camellia_play`), so E2's
panel is an ordinary libcosmic app plus a config line.

The topology decision from §3 stands and is now real: `camellia.window.
WindowManager` — the privileged enumerate/control surface — is offered by the WM
**into its own `#shell` collection**. The privilege boundary is a component-graph
fact rather than a check inside the WM, and it needs no `camellia_session.cml`
change at all, because everything the collection is offered is either from the
WM itself or already offered to the WM by the session.

### 7.5 Death and relaunch

The death signal is the **`ChildViewWatcher` channel closing**, the same pump
`watch_tile` uses for windows — and the same one B8 found had to be *pumped*
rather than awaited once. `GetStatus` is a hanging get that fires once and then
parks forever; the error on the parked call is the death.

On death: forget the view ref, drop the injector device, hide the transform,
clear the strut (§7.3), relayout, and schedule a relaunch. The backoff is a pure
state machine (`RelaunchPolicy`): doubling from 1 s to a 30 s cap, reset after
60 s of healthy uptime. **`DestroyChild` before every `CreateChild`**, including
the first: a child name that survived a WM crash would otherwise make every
subsequent launch fail with `INSTANCE_ALREADY_EXISTS`.

### 7.6 Config reload

`[[shell_surface]]` entries diff by **child name**, and the diff produces
`Launch` / `Stop` / `Relaunch` / `Reconfigure`:

- geometry-only change (anchor, size, zone, margin, layer) → **Reconfigure**:
  the component keeps running and only its viewport moves. This is the A4
  live-reload contract §6.3 asks for, and it is what makes "edit
  `exclusive_zone`, watch the work area change" a real test rather than a
  restart in disguise.
- URL change → Relaunch. Entry gone → Stop. New entry → Launch.

The sync is driven from `handle_message`'s funnel by a `shell_sync_pending`
flag set in `load_config`, for the same reason E0's observer notification lives
there: it is the one place guaranteed to run after every mutation, so no future
reload path can forget it. (It inherits H8's limitation unchanged — reload is
still keyboard-gated.)

### 7.7 The stub

`camellia_shell_stub` is a ~150-line component: `ViewProvider`, one Flatland
filled rect, `GetLayout` in a loop, credit-gated presents. No buffer, no sysmem,
no raster — `desktop.rs`'s trick, in a client. It doubles as B8's shell fixture
and as the thing that proves the *client* half of E1 needs nothing new.

### 7.8 Packaged config

The stub is enabled in the packaged `camellia.toml` as a 32 px top surface. Note
the trap that has now caught four tasks: `/data/camellia.toml` is copied once and
**never re-synced**, so an existing device needs its copy deleted (or the block
appended by hand) before any of this appears. B8's goldens are unaffected —
the harness installs its own config for the duration of a run.

## 8. Build results (2026-08-29)

Built, unit-tested off-device, and smoke-verified on FEMU. Operator QA (§9) is
still outstanding — everything below is what a machine could check.

**Unit tests** — 22 new in `layout/shell.rs` plus one packaged-config assertion,
covering §6's five headings: `anchored_rect` over the anchor x size x margin x
display table including degenerate and oversized cases; the corner rule as a
property (a top bar and a left bar cannot overlap, and the top bar owns the
corner); `effective_struts` per-edge MAX, zero-zone, removal-restores, and the
A6 composition (`maximized_rect` tracks a strut change); the config diff's four
outcomes with stops ordered before launches; and the backoff's storm, cap,
healthy reset and overflow. `fx test camellia_wm_tests camellia_shell_stub_tests`
is green.

**FEMU smoke** — the stub launches, embeds and lays out:

```
E1: fuchsia.component.Realm connected; shell collection available
E1: launching shell surface camellia_shell_stub (fuchsia-pkg://...)
shell stub: laying out at 1x1
E1: shell surface camellia_shell_stub view resolved
E1: shell surface camellia_shell_stub status ContentHasPresented
shell stub: laying out at 1920x32
```

and a screenshot has rows 0-31 at exactly the stub's colour across the full
width with row 32 at the desktop grey — so the anchored rect is right to the
pixel, and the colour round-trips exactly through the linear `SetSolidFill`
(C0 decision 8) and back out of Scenic's sRGB encode: `#1b1b1b` in, `(27,27,27)`
out.

**No regression in the resting scene.** B8's goldens pass at `worst=0` on all
ten crops, `blank_session` included. That is the check that matters for a task
which touches `layout_tiles`'s reorder block and `root_rect`: the harness
installs its own config, which has **no** `[[shell_surface]]`, so it is
measuring the WM with the feature present and unused — exactly the case a
z-order or strut regression would show up in.

**Note on the two-line launch failure path.** Every failure in
`launch_shell_surface` is logged and dropped, and the ones that leave a child
behind schedule a backoff relaunch rather than retrying inline. The one thing
that is *not* a graceful degrade is a missing `fuchsia.component.Realm`: that
is logged once at bring-up and disables shell surfaces entirely, which is the
same policy the cursor, the injector and the font provider use.

## 9. On-FEMU QA — **passed 2026-08-29**

Run by the operator against `camellia_wm/README.md`'s "Shell surfaces (E1)"
steps; the strut ones need a keyboard, and therefore a human, since no input can
be synthesised on this FEMU. Everything passed on the first round except
fullscreen (§10, §11), and passed after: the bar appears and is placed
correctly; maximize and both snaps respect the strut; tiling mode respects it; a
live `exclusive_zone` edit moves the work area **with no relaunch**; a
zero-zone surface lets floating windows pass under it; `ffx component destroy`
releases the strut and the surface returns with the delay doubling each time;
and `Mod+F` fullscreen covers the bar.

Note that a live reload is still keyboard-gated (H8), which for once is
convenient: the keypress that proves the reload is the same one that triggers it.

## 10. QA round 1 (2026-08-29): the fullscreen z-order bug

Operator QA passed everything except one thing, and found a defect E1 itself
introduced.

**Passing:** the bar appears and is placed correctly; maximize and both snaps
respect the strut; tiling mode respects it; the live `exclusive_zone` edit moves
the work area with **no relaunch**; with `exclusive_zone = 0` a floating window
moves under the bar and draws below it; destroying the child releases the strut
and the surface comes back, with the relaunch delay doubling each time.

**The bug: `Mod+F` fullscreen drew *under* the bar.**

The geometry was never wrong — `display_rect()` has ignored struts since A6, so
a fullscreen window has always been exactly the size of the display. The z-order
was wrong: E1 put shell surfaces in the `Top` band, which A7 defines as *above
every App window*, and a fullscreen window is an App window.

**Why it could not have been caught before E1.** This is the inverse of the C6
§11 lesson rather than an instance of it: not "gating a surface off is not the
same as removing what it was covering", but **"being the right size and being on
top are separate questions, and until now nothing could ever be in front of a
fullscreen window."** Every earlier fullscreen test had an empty band above the
App band, so the two questions had the same answer for free. E1 is the first
thing that can be in front of one, and it made them different questions on its
first day.

**The fix is layer-shell's own rule**, stated in one pure function
(`layout::shell::attach_order`) rather than as a special case in the reorder
block:

```text
background < bottom < windows < top < FULLSCREEN WINDOW < overlay
```

A fullscreen window covers the panel, and still sits below the `overlay` band so
that E5's notifications and E4's launcher can appear over it. With no fullscreen
window the order is `below ++ windows ++ top ++ overlay`, byte-identical to
before; with no shell surfaces at all it is the placement order unchanged, so
the pre-E1 desktop cannot have moved. All three are pinned by tests.

Note what the fix is **not**: it is not "hide the panel while something is
fullscreen". Hiding is a second piece of state to keep in sync with the model
(the C6c and D3b family of bug), and it would be wrong for a `bottom`-band
wallpaper, which a fullscreen window should cover without the wallpaper needing
to know. Ordering is the whole answer.

**Also changed by request:** the stub's colour is now `[theme] focused_color`
(`#1b1b1b`), the same background the WM draws behind a title bar and libcosmic's
own header colour, instead of the accent purple. Measured on device at exactly
`(27, 27, 27)`. E2's panel inherits it.

## 11. QA round 2: the fullscreen bug was *two* bugs

The z-order fix in §10 was necessary and not sufficient. Retesting found
`Mod+F` still stopping at the panel's bottom edge — this time because the window
was never the right size.

**`Workspace::relayout` clamped every floating window into the work area.**
`fullscreen_rect` is the *display*; the clamp bound is the *work area*; so
`Mod+F` set 1920x1080 at (0,0) and the very next layout pass shrank it to
1920x1048 at (0,32). Like §10's half, this could not have been seen before E1:
with no struts the work area **is** the display and `clamp_rect` is the
identity function.

So the bug had one symptom and two independent causes — geometry and z — and
fixing only the second made no visible difference at all. That is worth
remembering as a diagnostic habit: *when a fix that is definitely correct
changes nothing on screen, the thing you fixed was not the only thing wrong.*

**The fix, and why it is not just "skip the clamp":** A6-managed windows are now
exempt from the clamp — their rect is authored by the state machine from the
work area **and** the display, and re-clamping it afterwards against the work
area alone makes the layout a second authority for one property (D2 §8.1's
hazard, in a third place). But exempting them alone would leave them stale, so
`Workspace::reapply_managed_geometry(work_area, display)` re-derives every
maximized / fullscreen / snapped rect once per layout pass, called from
`layout_tiles` — no per-verb call sites, the same shape as D4's
`sync_focus_levels`.

**That second half fixed a bug nobody had reported.** The clamp could only ever
*shrink*, so a maximized window tracked the work area getting smaller and not
larger: dropping a panel's `exclusive_zone` to 0 left an already-maximized
window at its old size, with a 32 px band of desktop above it. It now grows
back. Four tests pin it: fullscreen surviving the layout, an ordinary window
still being clamped, and maximized and snapped windows following a strut change
in **both** directions.

## 12. The fullscreen bug's third half: hit order (2026-12-17)

Reported on Camellia Browser: fullscreen, its address bar and buttons could not
be clicked. Every press in the panel's 36 px strip went to the panel, drawn
under the browser and invisible.

§10 fixed the *drawing* order (`attach_order`: `top < FULLSCREEN < overlay`),
but the pointer hit list (`viewport.rs::hit_windows`) was a second statement of
the band order and never learned the fullscreen rule: popups first, then every
`top` and `overlay` surface, then the windows, then `bottom`. G5 had already
split it once for the same kind of reason (`bottom` surfaces had been listed
first). The A8 doc comment on `popup::interleave` said the hit list used the
same function as the stacking pass; it did not.

### 12.1 The fix: one order, kept

`layout::shell::stack_order` is the scene's whole bottom-to-top order:
`attach_order`, each popup chain spliced in above its parent
(`popup::interleave`), and the *raised* popups (§12.2) lifted to just under
`overlay`. `CamelliaWm::restack` computes it over ids -- the windows' order as
`layout_tiles` derived it (`motion.window_stack`: z-pin, park splice and swap
raise applied), the shell bands (greeter last, the display corners last in
`top`), the popup chains -- keeps it in `motion.stack`, and attaches it to
Flatland. `hit_windows` walks `motion.stack` front to back and keeps the
targets (popups whose view resolved, shell surfaces that take the pointer,
windows that are not closing). So the hit list is the scene, by construction,
including mid-transition; and it no longer allocates the ordering per mouse
sample: a window's rect and mode come from `Workspace::hit_info`, one lookup by
id, and the result vector is the only allocation. (A reused buffer, the second
list `hit_chrome` builds on a press, and a cheaper `TileId` clone wait for H2's
measurements on the NUC.)

`restack` runs from `layout_tiles` and whenever a popup is embedded. An
embedded popup is attached on top of everything, and nothing restacked it until
an unrelated layout: harmless while popups were also hit first, wrong once hits
follow the stack (a toast arriving over the launcher, a window's menu over a
fullscreen window, each drawn over what took its presses).

Press dismissal takes the same answer: `dismiss_popups_for_press` is given the
hover target the hit list resolved (`PopupTree::dismiss_for_hit`), not the
point, since a window, a raised toast or `overlay` can be in front of a popup
where the press lands. `PopupTree::hit` is test-only now.

A dialog of a fullscreen window stacks with it: `Workspace::in_fullscreen_band`
holds when the window or any window below it in its transient chain is
fullscreen (`Transients::any_in_lineage`). A transient is an ordinary
floating window (S3.3), so asking its own state drew a file chooser opened from
a fullscreen browser *under* the browser (since §10) -- and, once hits followed
the stack, made it unclickable while the browser refused presses for it.
Asking only the root, the first version, missed a dialog that is itself
fullscreen (`toggle_fullscreen` takes any floating window): it covered the
display under the panel, and its own dialog under it (from the review).

### 12.2 Toasts over a fullscreen window

A toast is a sticky popup of the panel's notifications applet, so in its
parent's place it was under a fullscreen window. `stack_order` takes a list of
`raised` popups and places them, with their own chains, just under `overlay`:
over every window, fullscreen or not, and under the launcher and the OSD.
Raised are the sticky popups of a `top`-band shell surface
(`CamelliaWm::raised_popups`): the toasts. A window's sticky popup is not
raised, so no application draws over a fullscreen window this way; nor does an
installed app's applet, whose popups are never sticky
(`Positioner::bounded_for_installed`, SEC3 §4).

### 12.3 Behind the curtain

`apply_curtain` dismisses the non-sticky popups only, so a toast survives a
lock (dismissing it would only have the applet ask to open it again, which the
curtain refuses). It is covered by the curtain's fill, and with this change it
is not a pointer target either: `popup_hit_window` admits behind the curtain
only a chain hanging from the greeter (`Curtain::allows_popup`), so a toast
cannot take a press under the lock screen, even with the greeter gone and the
fill over everything. Each branch of `hit_windows` asks the curtain itself:
the window branch refuses every window while `Curtain::places_windows` is
false, although `layout_tiles` then places none, so a stale stack cannot
make one a target.

### 12.4 Changed to match the screen, and tests

Besides the fullscreen case: a popup is hit just above its parent rather than
above every window (a window raised over another window's menu takes the press
where it covers it), and within a band the surface drawn later wins an overlap.

Unit tests: `stack_order` (the fullscreen case, the ordinary band order, a
raised toast over a fullscreen window and under `overlay`, a nested raised
popup kept in its chain), `Workspace::in_fullscreen_band`,
`PopupTree::dismiss_for_hit` (a press on what covers a popup dismisses it),
`Workspace::hit_info` (agrees with `windows_for_hit` window by window),
an installed applet's popup never among the raised. T3: `fullscreen_over_panel`
(the panel's strip is the panel's, then the window's while fullscreen, with a
click there keeping the window fullscreen and focused), `toast_over_fullscreen`
(a toast posted while fullscreen, through the harness's new `notify` step: drawn
over the window, the pointer's on the card, the window's beside it; golden),
`fullscreen_dialog` (the file chooser opened from a fullscreen window drawn and
hit over it; golden).

Not covered on device: the launcher over a raised toast (they do not overlap at
1920x1080) and a click on a fullscreen window over a panel menu; both are
`stack_order`'s and `dismiss_for_hit`'s unit tests.
