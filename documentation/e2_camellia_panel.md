# E2 — `camellia_panel`

Camellia's top bar, and the **first real shell client**. E1 built the second
view class and proved it with a solid-colour stub; this replaces the stub with
something a person would look at.

**Status:** design, 2026-09-06. Build not started.

---

## 0. What was verified first

Every task in this project that checked its premises before writing found at
least one of them false. Three were checked here; **all three hold**, which is
itself the most useful thing in this document, because it means E2 is a small
task wearing a large name.

**(1) A libcosmic application *is* a shell surface, unmodified.**
`winit_fuchsia_runtime::bootstrap()` serves `fuchsia.ui.app.ViewProvider` and
blocks until `CreateView2` (`lib.rs:195-230`) — byte for byte the contract
`camellia_shell_stub` implements by hand (`shell_stub/src/main.rs:88-115`) and
the one `camellia_wm/src/shell.rs` drives. The window manager cannot tell the
difference between a stub, a panel and an application, and does not need to.
So the panel is `bootstrap()` + `cosmic::app::run`, exactly like
`cosmic_hello_app`.

**(2) `#shell` is already offered everything a libcosmic application needs.**
E1's collection carries `fuchsia.sysmem.Allocator`, `fuchsia.sysmem2.Allocator`,
`fuchsia.tracing.provider.Registry`, `fuchsia.ui.composition.{Allocator,
Flatland}`, `fuchsia.fonts.Provider`, the `icons` directory,
`fuchsia.ui.input3.Keyboard`, and both `camellia.window` surfaces
(`camellia_wm.cml:108-158`). E1 anticipated this in a comment — *"so an E2
panel gets the same fonts the apps and the WM chrome do"* — and it is correct.
**No `.cml` change to the window manager or the session is needed.**

**(3) One gap, and it is deliberate.**
`camellia.window.WindowGeometryRegistry` is *not* offered to `#shell`, and the
runtime connects to it unconditionally at `Message::WindowCreated`
(`window_loop.rs:704`). It degrades to one `WARN` per launch and nothing else.
Leaving it unrouted is the right call: A3's registry stores a *window's*
preferred geometry keyed by component URL, and a shell surface's size comes
from `camellia.toml`. Routing it would let a panel write a saved geometry that
nothing will ever read and that A3.5 would have to learn to ignore. One warning
is cheaper than one more thing for the geometry code to know about.

---

## 1. Goals & Non-Goals

### Goals

- A **top bar** that looks like part of the desktop rather than a placeholder:
  COSMIC typography, COSMIC spacing, the system fonts K2 already provides.
- A **clock**, which is also the first thing in Camellia to use
  `iced::time::every` — the capability A8 phase 0 enabled tokio for and which
  nothing has called since.
- A **system-menu button** that opens a **Camellia popup** (A8 phase 3). The
  panel is the first surface that genuinely needs one: a 32 px strip cannot
  contain a menu, which is the entire reason the popup class exists.
- Correct behaviour as a shell surface: it reserves a strut, it is on every
  workspace, a fullscreen window covers it, and windows never pass over it.

### Non-Goals

- **The applet host.** That is A8 phase 4, which depends on this. v1's clock is
  *in-process*, not an applet, and is deliberately written so that phase 4 can
  move it out (F2) without the panel changing shape.
- **Blur.** See §2. It is not deferred, it is unavailable.
- **A dock, a launcher, notifications.** E3, E4, E5.
- **Multi-monitor panels.** One display, per G2.

---

## 2. Translucency, blur, and C4

E2's roadmap acceptance says *"translucent panel renders a libcosmic UI,
anchored top, blur-ready"*. Two of those three words need settling against
decisions taken since it was written.

**Translucency is allowed, and C4 does not forbid it.** C4's standing rule is
about the *window manager*: "Camellia composites translucent things meant to be
seen through (shadow, snap preview, hover glow); **it does not make opaque
things translucent to mean something**." That is a rule about `SetOpacity` on a
surface the WM owns, taken because Flatland has no group opacity
(`flatland.fidl:666-674`) and because an unfocused-dim read backwards on a real
desktop.

A panel that *renders* alpha into its own buffer is a different mechanism
entirely: the client composes its own pixels, and Scenic blends the finished
image once. It is the same thing a CSD window does with its rounded corners,
and it already works — C2 §12 fixed both runtimes from `BlendMode::Src` to
`SrcOver` precisely so a client's transparent pixels let the desktop through.
So a translucent panel costs nothing and breaks no rule. **It is a libcosmic
theme choice, not a compositor feature.**

**Blur is unavailable, and should be recorded as such rather than deferred.**
There is no backdrop-blur primitive in Flatland — a surface cannot read what is
behind it — and Camellia's clients rasterize on the CPU with tiny-skia, so even
if a readback existed, blurring a full-width strip per frame would cost more
than everything else on screen combined. Epic W (`wgpu`) changes the second
half of that but not the first.

What replaces it: a **flat translucent fill** over C3's mid-grey desktop, which
is what "blur-ready" was reaching for and is honest about what it is. The
alternative worth trying on device is fully opaque; the design's default is
translucent because a bar that shows a hint of the wallpaper reads as part of
the desktop rather than a bite taken out of it.

---

## 3. What v1 contains

A single row, laid out with `theme::spacing()`:

| Slot | Contents | Notes |
|---|---|---|
| Start | Workspace indicator | Reads E0's `WatchWorkspaces` — the panel is the **first `WindowManager` client that is not the probe** |
| Centre | Focused window's title | E0's `WatchWindows`; proves C1b's title feed end to end from a second process |
| End | Clock, then a system-menu button | `iced::time::every(1s)`; the button opens a popup |

Each of the three is a function returning an `Element`, so phase 4 can replace
any of them with an applet viewport without touching the layout.

**The system menu's popup is the acceptance that matters most**, because it is
the first popup anchored to a *shell surface* rather than a window — the case
§2.2 of the A8 design is written around and the one phase 4's applets need.
`popup::open` takes the parent koid, and a shell surface has one; `CreatePopup`
already accepts a shell surface as a parent (`popup.rs::surface_for_koid`
resolves windows, shell surfaces and popups, and that branch has never run).

---

## 4. Configuration

One block, replacing the stub's:

```toml
[[shell_surface]]
url = "fuchsia-pkg://fuchsia.com/camellia_panel#meta/camellia_panel.cm"
anchor = "top"
layer = "top"
size = 36
exclusive_zone = 36
```

`size` rises from the stub's 32 to 36 because a clock and a menu button need
more than a bar of colour; it is in design units and G1 scales it. **The
packaged-config trap applies**: a device with an existing `/data/camellia.toml`
keeps the stub until that file is deleted. This is the fifth task to hit it.

---

## 5. Files

```
camellia_panel/
  BUILD.gn
  meta/camellia_panel.cml     the app's own `use` list (matches SS0.2)
  src/main.rs                 bootstrap() + cosmic::app::run
  src/view.rs                 the three slots
  src/shell_client.rs         E0 WatchWindows/WatchWorkspaces hanging gets
camellia_wm/camellia.toml     the [[shell_surface]] block above
```

`shell_stub` is **kept**, not deleted: it is E1's regression fixture and the
only shell surface with no dependencies on fonts, icons or E0.

---

## 6. Testing

**Pure (host).** Little, and that is correct — the panel is a client, and its
layout is libcosmic's. What *is* pure and worth testing is the reduction from
E0's snapshot to what the bar shows: focused-title selection when nothing is
focused, when the focused window has no title, and when a title is too long for
the centre slot.

**On device (FEMU).**

1. The bar renders at 1920x36 with real text, and the work area shrinks: a
   maximized window stops below it.
2. The clock ticks. **This is `iced::time::every`'s first use** and therefore
   tokio's time driver's first real exercise (A8 phase 0 §14.2).
3. The system-menu button opens a popup that **escapes the bar** — the check
   that a 32-pixel-tall surface cannot fake.
4. **D2e's inherited check, which could not be run before now:** with the panel
   up, swap two tiled windows (`Mod+Shift+L`). Neither may pass over the panel
   at any point in the animation. `layout::stacking::raise_over` is written to
   make this true by construction; this is the acceptance that confirms it.
5. `Mod+F` fullscreen still covers the panel (E1 §7.7's two-bug fix, re-run
   with a surface that has content).
6. **Idle still settles to 0 presents/s** — with a clock on screen, the panel
   presents once per second and nothing else does. This is the first standing
   animation Camellia has ever had, so it is also the first honest test of
   whether B10's idle property survives a desktop that is never fully still.
7. B8's goldens: the existing ten crops are captured with the harness's own
   config, which has no shell surface, so they must be unchanged. A new panel
   scenario is worth adding once the bar's content is settled.

---

## 7. Decisions taken (2026-09-06)

Answered by the operator, and the design above is written to them:

1. **Opaque, in the stub's dark grey**, configurable in `camellia.toml`.
   Mechanically this became `[[shell_surface]] background`, painted by the
   **window manager** as a Flatland filled rect behind the client's viewport --
   `desktop.rs`'s exact mechanism, one transform and no buffer. The window
   manager paints it because that is what makes it configurable *here*: the
   panel is a separate component that cannot read this file, and the
   alternatives were structured config for a dynamic child (E1 §7.3, still
   unverified) or a new method on `camellia.window`. The panel draws its
   content on a transparent ground; `background = ""` opts a surface out.
   A colour edit is a `Reconfigure`, not a relaunch. **`background` had to be
   added to `geometry_key`** for that to be true -- see §11.1.
2. **No focused-window title.** The centre slot is the clock.
3. **`Sunday 6 Sep 20:00`.** Day-of-month unpadded, time padded.

Layout, start to end: **system menu** (the macOS position), **workspace
indicator**, **clock** (centred), **"Applets"** placeholder.

### 7.1 What is not wired, and why it is its own task

**The workspace indicator has no data.** The slot exists and renders nothing
until a `Workspaces` message arrives, and nothing sends one yet.

This is not an oversight in the layout; it is an **executor boundary** that E2
uncovered and that no previous task had to cross. E0's `WatchWorkspaces` is
FIDL, and FIDL proxies only make progress on a `fuchsia_async` executor -- but
an iced `Subscription` runs on the application's executor, which since A8 phase
0 is **tokio**. A subscription cannot simply hold a proxy: it would never wake.

`winit_fuchsia_runtime::bootstrap()` already owns the answer's raw material --
a worker thread running a `LocalExecutor` for exactly this reason -- so the
shape of the fix is a bridge: FIDL on the worker, an `mpsc` into an iced
`Subscription::run` on the tokio side. What it needs is a small piece of public
runtime API, and it should be designed once rather than improvised here,
**because A8 phase 4 needs the identical bridge**: an applet host talks
`camellia.applet` from inside a libcosmic application.

Recorded as **E2a**, and it is the natural first half of phase 4's runtime
work rather than a loose end of E2's.

## 8. Superseded: open questions at design time

1. **Translucent or opaque by default** (§2). The design says translucent; it
   is one theme value either way and worth deciding by looking.
2. **Does the centre slot show the focused window's title at all?** It proves
   E0 and C1b end to end, which is worth something, but no COSMIC panel does
   this — GNOME does, macOS does, COSMIC does not. It may read as foreign.
3. **The clock's format** (24h vs locale) — and note that libcosmic's own
   calendar strings are in the `.ftl` §18.1 embedded, so month names are
   available if wanted.

## 9. The first FEMU run: a panel with nothing on it

The bar appeared in the right place, in the right colour, and was empty. The
log showed the component launching, its fonts loading, its view resolving and
`ContentHasPresented` -- everything working, and nothing to see.

**`cosmic::app::run` does not know the panel is chrome.** `view_main`
unconditionally prepends a `header_bar()` when `core.window.show_headerbar` is
set (`app/mod.rs:775`) and pads the content by `border_padding` when
`content_container` is; both default to true. libcosmic's header bar is **47
logical pixels** and the panel is 36, so the header alone more than fills the
surface and the row was laid out below the visible area. What remained on
screen was the *window manager's* background rect -- which is why the bar
looked present but blank rather than absent.

The fix is the flag block `cosmic::applet::run` sets for precisely this reason
(`applet/mod.rs:558-563`): `show_headerbar = false`, `content_container =
false`, `sharp_corners = true`, no window controls, `use_template = false`,
`border_padding = 0`. Camellia cannot call that entry point -- it is
Wayland-only, §17.10 tier 2 of the A8 design -- so **a shell client sets them
itself**, and anything embedded in a strip rather than given a window of its
own needs the same block. Worth stating as a rule, because it is not
discoverable: the panel is the first thing Camellia has built that is *chrome
written as an application*, and `cosmic::app::run`'s defaults are all aimed at
the other case.

**A second thing the run confirmed, cheaply.** `Resizing surface to 1920x43`
is G1 working end to end on a shell surface: 36 design units at `[scale]
factor = 1.2` is 43 device pixels, and the panel asked for exactly that without
knowing anything about scale beyond `WatchScale`.

**Two expected warnings, both already documented.** `No capability available
at path /svc/camellia.window.WindowGeometryRegistry` is §0.3's deliberate
omission. `WatchFocused`/`WatchState never accepted koid` is the runtime's
focus pump meeting a koid that is not a window -- a shell surface never takes
focus, so the rejection is correct. That pair is noisier here than it is for a
popup (A8 phase 3 cut it there with `start_popup_pumps`), and the same
treatment for shell surfaces belongs with **E2a**, which is the task that
introduces a runtime-side notion of a client that is not a window.

## 10. Close-out (2026-09-06)

**Verified on FEMU.** The bar renders in `#1b1b1b` with the hamburger at the
left, the date centred and the "Applets" placeholder at the right. Maximizing
stops below it. `Mod+F` covers it. **With the panel up, no window passes over
it during a tiling swap.** The clock ticks. The menu button reports its press.

**Four things to remember.**

**(1) The premises held, which is why E2 was small.** A libcosmic application
*is* a shell surface unmodified, and `#shell` was already offered everything
one needs. E2 added no capability, no `.cml` change to the window manager or
the session, and no protocol. It is a new crate, one config block and one
filled rect.

**(2) A shell client must set the applet flags itself** (§9). `cosmic::app::
run`'s defaults -- a header bar and border padding -- are aimed at applications
with windows, and on a 36-pixel strip the header alone more than fills the
surface. The failure looks like a working panel with nothing on it, because the
window manager's own background rect is still there. This is not discoverable
from the symptom and it will recur for every applet in phase 4.

**(3) A7's guarantee is confirmed rather than merely argued.** D2e wrote
`layout::stacking::raise_over` as a *relative* raise specifically so a swapped
window could not be lifted over a `Top`-band surface, and recorded that the
check "could not be run before the panel existed". It has now been run, and it
holds. Worth noting that the check took eight days to become possible and about
four seconds to perform -- writing the acceptance down at the time is what made
it cheap.

**(4) G1 works on a shell surface, and nobody had checked.** `36` design units
at `[scale] factor = 1.2` resized the panel to `1920x43`, and the panel knows
nothing about scale beyond asking `WatchScale`. G1's own QA covered windows and
E1's stub is a solid rect with no content to mis-scale.

### 10.1 Known costs, unmeasured

**The clock subscription fires once a second and the text changes once a
minute.** `iced::time::every` has no filter, and iced re-renders on any message
(`needs_redraw = !messages.is_empty()`, `winit/src/lib.rs:1434`), so the panel
lays out and paints 60 times more often than its pixels change. Whether each
of those reaches a present is a two-minute Inspect check on `presents_total`
that has not been done.

It matters more than it sounds, because **this is Camellia's first standing
animation**: B10's "idle settles to 0 presents/s" has been an unqualified
property of the desktop until now, and it is now qualified by "unless a panel
is running". The fix is not obviously a one-liner -- `every` is a fixed
interval with no way to skip a tick -- so it wants measuring before it is
designed. Recorded here rather than in the roadmap because it may turn out to
cost nothing.

### 10.2 Deliberately not done

- **The workspace indicator has no data** -- §7.1, blocked on **E2a**, the
  FIDL-to-iced executor bridge that A8 phase 4 also needs.
- **The system menu logs rather than opening a popup.** The popup class is
  built (A8 phase 3) and `CreatePopup` already accepts a shell surface as a
  parent -- that branch of `surface_for_koid` has still never run. It is one
  call once the panel has something to put in the menu, which is phase 4.
- **The launch-time warning flood is left for phase 4.** `bootstrap()` starts
  the full pump set, so `WatchFocused`/`WatchState` are rejected for a koid
  that is not a window and the retry loop burns its whole budget: 100 attempts
  at 100 ms, twice, **200 rejected FIDL round trips over 10 seconds per panel
  launch**. The rejection is right -- a shell surface has no focus and no window
  state, and E0 rejects rather than parks so no responder leaks -- and the
  *retry* is what is wrong, because for a shell surface the koid will never
  resolve. Phase 3 already fixed the same thing for popups
  (`start_popup_pumps`). The missing piece is a runtime notion of "this client
  is not a window", which is **E2a's** other half; fixing it now with an env
  knob would be a second mechanism phase 4 subsumes.
- **No B8 golden for the panel.** The harness's own config has no shell
  surface, so the existing ten crops are unaffected; a panel scenario is worth
  adding once its content stops changing.

## 11. Seconds, and a real system menu (2026-09-06)

Two operator-requested tweaks, and the second is the first genuine consumer of
the popup class.

**The clock shows seconds** (`Sunday 6 Sep 21:27:01`). Not cosmetic: a
minutes-only clock and a stopped one are indistinguishable for up to sixty
seconds, so seconds are what let the panel be *seen* to be alive. Three new
tests, including a sweep of a whole day that would catch an off-by-one in the
remainder arithmetic -- which a minutes-only display would have hidden.

**The system menu opens a real popup.** 360x300, anchored to the button's
measured rectangle, with icons on every row, dividers between groups, and two
nested pages (Apps, Recent Items). This is:

- the **first popup anchored to a shell surface** rather than a window, which
  is the branch of `popup.rs::surface_for_koid` that had never run and the
  case A8 §2.2 was written around;
- the **reason the popup class exists**, demonstrated rather than argued: a
  300-pixel menu cannot live inside a 36-pixel bar, and no in-surface overlay
  can leave the surface it is drawn in.

**Nesting is a drill-down, not a fly-out, and that is a choice.** A fly-out
would have to leave the popup's bounds, which on Camellia means a **second
popup anchored to the first** -- a chain, which phase 3 supports and which has
still never been exercised. That is a good future test and a bad way to ship a
first menu: it doubles the surfaces, the dismissal paths and the placement
arithmetic to serve a submenu of three items. Drilling in and back is one
popup and reads correctly at this width. The chain remains the natural next
test of phase 3.

**Icons: yes, and they are verified names.** libcosmic takes them by name from
the routed `/icons` set (K1's `camellia_icons`), and **renders a blank for a
name it cannot find** -- a typo is invisible rather than loud. Every name in
`menu.rs` was checked against the packaged list, and a test asserts that every
non-divider row has both an icon and a label, so a future edit that adds a row
without one fails on the host rather than on screen.

**Every menu action logs rather than acts, and they are one gap not six.**
Launching wants `fuchsia.element.Manager`; Sleep, Restart, Shut Down and Lock
Screen want a session-lifecycle protocol that is not routed to `#shell`. Both
are FIDL from inside a libcosmic application, which is **E2a** -- so they share
one stub instead of each growing its own.

`menu.rs` is pure and holds the model rather than the view: what is in the menu
and which page is showing are the only testable things here, and neither needs
a renderer. Seven tests, including that no page begins or ends with a divider
(which reads as a rendering bug) and that every nested page has a heading to go
back from (a page without one is a dead end).

### 11.1 The background was not live-reloadable, and the test that said so was wrong too

`§7` claimed a colour edit is a `Reconfigure` because `background` sits
*outside* `geometry_key`. That was backwards, and the test written to pin it
asserted the wrong outcome, so the two agreed with each other and not with the
code.

`diff` compares specs by `geometry_key`, and a field absent from the key is a
field a change to which produces **no action at all**: the stored spec is never
replaced, so `layout_shell_surfaces` goes on painting the old colour. Editing
`background` in a running `camellia.toml` would have done nothing, silently.

`background` is now *in* the key. The comment on it has been rewritten too,
because the name was the source of the confusion: `geometry_key` has never been
about geometry, it is about **what can change without restarting the
component**, and every field in it is there for that reason rather than because
it moves the surface.

Two things worth keeping from a five-line fix. **A test that encodes the same
misunderstanding as the code passes**, and this one only failed because the
misunderstanding was about a *third* thing (which variant `diff` returns) --
had I asserted "nothing happens", it would have gone green and shipped a dead
config key. And **the packaged-config test earned its keep again**: changing
the panel's `size` and URL broke `the_packaged_config_agrees_with_the_code_
defaults` and `a_scaled_config_is_in_device_pixels` immediately, which is
exactly what E1 wrote them for -- a `[[shell_surface]]` block that stops
matching produces no error, just a bar in the wrong place.

## 14. The menu's washed-out surface, measured (2026-09-08)

The operator's screenshot was decoded with B8's own PNG reader rather than
described, which is what ended three rounds of guessing. Sampled across the
popup's edges:

| | value |
|---|---|
| desktop | 129 |
| shadow, darkest | 80 |
| menu surface | 102 |
| menu text, peak ink | 146 |
| panel | 20 |

**Two things fell out of that immediately.** There is **no light ring** on the
left, right or bottom mid-edges -- the scans go shadow -> surface monotonically,
so what read as an "outline" is the boundary between a mid-grey surface and the
shadow. And the surface is **102 against a panel at 20**: the menu was drawing
on the *raised component* colour, five times lighter than the bar it hangs from,
with text at 146 for a contrast ratio of about 1.4:1.

The cause was a fix of mine, applied in the wrong direction. When the rows
looked lighter than the container, I matched the **container to the rows**
(`Container::List`, `component.base`) instead of the other way round -- so the
whole menu became the raised colour rather than the surface colour.

**The idiomatic pair exists and is what libcosmic's own applet menus use:**
`Button::AppletMenu` for rows (`applet/mod.rs:609`) and
`applet::popup_container`'s style for the surface (`applet/mod.rs:371-388`).
`AppletMenu` is also the answer to the *other* failed attempt: it paints
`text_button` -- clear at rest, highlighting on hover -- **and explicitly writes
`background.on`** for text and icons, which is exactly what `Button::Transparent`
did not do (its `TRANSPARENT_COMPONENT.on` is `rgba(0,0,0,0)`, hence black text).

**A third defect came with it, unreported.** `Container::List` rounds at
`radius_s` (8) while the window manager cuts this popup's shadow at
`popup_corner_radius` = 16 = `radius_m` -- chosen in A8 §17.1 *precisely* so the
shadow's inner arc meets the client's corner. The two disagreed by eight pixels
at every corner: **C6 §10's crescent in its third place**, and it would have
outlived the colour fix. The container now states `radius_m` explicitly.

**The standing lesson is about method, not colour.** Three rounds were spent
reasoning about what a light-grey ring *could* be, and the answer came in one
step from decoding the screenshot the operator had already provided. Camellia
owns a PNG decoder written for exactly this (B8's `pngio.py`, stdlib-only, no
install) and it works just as well on a hand-taken screenshot as on a golden.
**When a visual complaint has a picture attached, measure the picture first.**
