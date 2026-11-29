# C9 -- Client corner-state agreement

*Design 2026-09-12 (supersedes the ROADMAP_WM note of 2026-09-05, which
assumed COSMIC's own corner policy). Build, unit tests and FEMU QA follow.*

## 0. Facts (verified in source)

1. **The window manager's corner policy is C2 §13:** a window is rounded in
   every state except fullscreen, where owning the whole display means the
   content must be an unbroken image. The mask, the ring bands and the shadow
   all derive from one `corners::rounding_for`.
2. **The radius is the theme's** since G3: `radius_s + 4` (libcosmic's own
   rule, `app/cosmic.rs:1844`), published in the chrome table and consumed
   by the WM; libcosmic computes the same number from the same `Theme` for the
   client's content. One source, two readers.
3. **libcosmic squares a main window's corners on its own rule:** on a
   non-Wayland platform every `WindowResize` asks `is_maximized(id)` and sets
   `core.window.sharp_corners = maximized` (`app/cosmic.rs:806-834`). That is
   COSMIC's policy -- square when maximized or tiled -- and on Fuchsia
   `is_maximized()` is C6c's collapsed flag (SNAPPED and FULLSCREEN report as
   maximized so the restore glyph appears). So a maximized or snapped window
   squares its content **exactly where the WM rounds its ring**, and the two
   disagree by a full corner.
4. **libcosmic rounds nothing on a secondary window.** `view(id)` returns
   `view_window(id)` untouched for any id that is not the main window
   (`app/cosmic.rs:757-763`); the rounding of a secondary toplevel is the
   *compositor's* job on Wayland, done through the corner-radius protocol the
   `corners()` helper feeds. Fuchsia has no such protocol and the WM cannot
   mask a client's pixels (C2: Flatland clips to rectangles only), so a
   secondary window is square content inside a rounded ring, and its content
   shows outside the ring's arc at every corner.
5. `sharp_corners` is one flag on `Core::window`, guarded to the main id;
   there is no per-window corner state anywhere in libcosmic.

## 1. The rule

**One corner policy, the window manager's, followed by the client.** Rounded
in normal, maximized and snapped states; square in fullscreen, where the
client's content must reach every display pixel. The client does not decide;
it is told. This is the operator's stated requirement and it is also the only
coherent option -- the ring and shadow are the WM's, so a client rounding
differently can only ever produce a crescent or a bleed.

## 2. The signal, and why it is not `is_maximized`

`WindowSelf.WatchState` (C6c) already delivers the WM's state to the runtime
on every change. The runtime's `inject_window_state` gains a **third**
boolean, `fullscreen`, beside `maximized` and `minimized`, and
`winit-fuchsia`'s `Window::fullscreen()` reports it (it returned `None`
unconditionally). No new protocol.

`is_maximized` stays the collapsed flag it is: it drives the maximize/restore
glyph, which *wants* SNAPPED and FULLSCREEN to read as "restorable". Corners
want a different question -- *is this window fullscreen* -- and asking the
same flag for both is fact 3's bug in the making. iced already has the query:
`window::mode(id)` resolves through `Window::fullscreen()`.

## 3. The fork edits (all `cfg(target_os = "fuchsia")`)

1. `WindowResize` fetches `window::mode(id)` beside `is_maximized(id)` and
   emits `Action::WindowFullscreen(id, bool)`; **on Fuchsia `WindowMaximized`
   no longer touches `sharp_corners`**. The fullscreen action writes a
   per-window map, `Core::sharp_by_window`, and mirrors the main window's
   entry into `core.window.sharp_corners` so `view_main` is unchanged.
2. `view(id)` for a secondary window wraps `view_window(id)` in the same
   rounded, window-background container `view_main` builds -- the Fuchsia
   stand-in for what the compositor does on Wayland -- with the radius from
   the theme and the per-window sharp flag. A secondary window then rounds
   exactly as the main one and squares in fullscreen the same way.

The application changes nothing: the multi-window fixture's `view_window` is
untouched.

**Build note (2026-09-12):** the Fuchsia `WindowMaximized` arm also leaves
`Core::window.is_maximized` alone, and that is deliberate rather than an
omission. `Cosmic::style()` paints an **opaque application background** for a
maximized window (`app/cosmic.rs`, the `!frosted_maximized_apps` branch),
which on Wayland the compositor clips and on Fuchsia would fill the very
corners this task is about -- the exact shape of §0 fact 3 one layer down.
That flag was never set on Fuchsia before C9 either (the restore glyph comes
from winit's `is_maximized`, not Core's), so nothing is lost. The secondary
container also copies `view_main`'s `padding(1)` around its 1 px divider
border, so the content does not draw under the border.

**First FEMU pass (2026-09-12):** main windows correct in every state; a
secondary window still bled at its **top two corners** only. The wrapper
cannot clip its child, and the child was the culprit: the fixture's secondary
view is `Container::WindowBackground`, whose style rounds only the *bottom*
corners -- on Wayland the compositor clips the top ones, and the header bar
above them is transparent off-SSD, so nothing else rounds them. On Fuchsia the
style now rounds all four (`theme/style/iced.rs`, `cfg` split). It stays safe
in fullscreen because the wrapper paints the same base colour square beneath
it, so a rounded corner over a square one of the same colour is invisible.
The general shape: **any opaque surface an app paints at a window's edge is
a corner the compositor would have clipped**, and each such libcosmic style
needs the Fuchsia rule stated once.

**Second finding, same pass: the wrapper double-bordered every popup.** A
popup is a secondary window to iced, so `Cosmic::view` wrapped the clock's
popover -- which draws its own `radius_m` surface with a 1 px divider -- in a
second border at the window radius. The signal that separates them already
exists and was being thrown away: `window::Settings::decorations`, `false`
for every popup and `true` for a toplevel. `winit-fuchsia` now keeps it
(`Window::is_decorated` returned a constant `true`), iced's runtime gains
`window::is_decorated(id)` (a `GetDecorated` oneshot beside `GetMode`), and
libcosmic asks at `Opened` and at every resize, keeping
`Core::undecorated_windows`; an undecorated window's `view_window` is
returned bare. Asking at open matters: the first frame is what a fade-in
shows, and waiting for the first resize would have shown one frame of the
double border.

## 4. Radius agreement at a fractional scale

The WM rounds at `round(radius * factor)` in device pixels (14 at 1.2); the
client draws `radius` logical through iced, 14.4 device, anti-aliased. The
difference is under half a pixel and lands inside the ring's 1-4 px band.
Recorded rather than fixed: both now read the same theme value, and the only
way to close the last 0.4 px is to publish a device radius to clients, which
would put a second unit on a wire that G1 kept logical on purpose.

## 5. Acceptance

A client-decorated window -- main **and** secondary -- shows no content
outside the ring's arc and no desktop inside it, at any corner, in normal,
maximized and snapped states; in fullscreen the content covers the display.
Both at scale 1.0 and 1.2, and under a theme with a small radius (Newspaper)
and a large one (Rose-Pine). B8 cannot stage maximize, snap or fullscreen
(no `Mod` chord can be synthesised on FEMU), so this is the operator's pass,
with the normal-state secondary window pinned by a new B8 scenario.

## 6. Close-out (2026-09-12, QA'd on FEMU by the operator)

**Acceptance met.** A client-decorated window -- main and secondary --
shows no content outside the ring's arc and no desktop inside it in normal,
maximized, snapped-left and snapped-right states; fullscreen covers the
display square; popups (the clock's, the panel's system menu) wear one
border. Verified under the dark theme (Rose-Pine) and light (Newspaper).

**What shipped**, all `cfg(target_os = "fuchsia")` in the two forks, plus
one runtime edit:

- `winit-fuchsia`: `WindowState::fullscreen` beside `maximized`, reported by
  `Window::fullscreen()`; `Window::decorated` from the attributes, reported by
  `is_decorated()` (it returned a constant `true`).
- `winit_fuchsia_runtime/src/input.rs`: the `WatchState` pump passes the
  third flag (`winit_state_flags` returns `(maximized, minimized,
  fullscreen)`).
- iced runtime: `window::is_decorated(id)` (`GetDecorated`, beside
  `GetMode`), handled in `iced/winit/src/lib.rs`.
- libcosmic: `Core::sharp_by_window` and `Core::undecorated_windows`;
  `Action::WindowFullscreen` and `Action::WindowDecorated`, fed from
  `WindowResize` (and `Opened` for the decorated query); `WindowMaximized`
  no longer squares corners on Fuchsia; `Cosmic::view` wraps a decorated
  secondary window in `view_main`'s rounded window container and returns an
  undecorated one bare; `Container::WindowBackground` rounds all four
  corners.

**Three findings, one per FEMU round, all of the same shape** -- a surface
the compositor would have clipped on Wayland, painted square by the client:

1. `Core::is_maximized` must stay unset: `Cosmic::style()` paints an opaque
   application background for a maximized window, which refills the
   corners (§3 build note).
2. `Container::WindowBackground` rounded only its bottom corners, because
   the compositor owned the top ones; the fixture's secondary view is exactly
   that container under a transparent header bar (§3 first pass).
3. The wrapper double-bordered every popup; `decorations: false` was the
   signal, and it had to be asked at *open*, not only at resize, or the
   fade-in shows one wrong frame (§3 second finding).

**Deliberately not done:** the §4 fractional-scale residual (under half a
pixel, inside the ring band) stays recorded, not fixed; B8 gains no new
scenario, because a normal-state secondary window needs the fixture's
button pressed and no pointer input can be synthesised on this FEMU (the
standing B8 blocker), so C9 is operator-verified like every state-dependent
chrome task before it.

**Standing rule for the fork:** on Fuchsia, *every* opaque surface a
libcosmic window paints at its edge must round itself, because nothing
downstream will. `view_main`, `Cosmic::view` and `WindowBackground` now say
so once each; a new edge-painting style is a new instance.
