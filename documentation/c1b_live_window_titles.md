# C1b — Live window titles (`WindowSelf.SetTitle`)

Status: **design + build** (2026-08-23). Completes the title feed C1 left open
(`c1_titlebar_text.md` §8.3) and rides E0's existing `camellia.window/WindowSelf`.

## 1. Goals & Non-Goals

### Why the title feed was missing

C1 draws a titlebar but had no *live* title source. `wm::extract_title` reads
element **annotations**, which are supplied once by whoever called
`ProposeElement` and cannot be changed by the running element — C1 §8.3
recorded exactly this and named the fix: *"a client-driven, changing title
needs a method on E0's `WindowSelf`."* This is that method.

The reported symptom was that `cosmic_gallery_app`'s
`core.set_header_title("Camellia DE Gallery App")` never appeared in WM
chrome. Three breaks, stacked:

1. **`set_header_title` was not a window title.** It set libcosmic's *header
   bar* text (`Core::window.header_title`, drawn by the app inside its own
   surface). The window title is `Core::title`, written only by
   `ApplicationExt::set_window_title` — which the gallery never called, which
   is why the log showed `WindowAttributes { title: "" }`. §3.0 changes this.
2. **`winit-fuchsia`'s `Window::set_title` wrote a `Mutex<String>` nobody
   read.**
3. **The WM had no live title input at all** (above).

### Goals

- An application sets its title the way it already does — one call,
  `set_header_title` — and it reaches the WM chrome and the shell-facing
  window list, updating whenever the app changes it.
- **No second app-facing API.** A Camellia app must not have to call
  `set_header_title` and `set_window_title` in lockstep; that is a duplicate
  API that gets forgotten exactly once per app.
- A running application can set and update the title of its own window over
  `camellia.window/WindowSelf`, and WM chrome re-rasters exactly that one tile.
- E0's `WindowManager` snapshot reports the same live title, so a dock or
  window switcher (E3/F6) shows what the titlebar shows. (C1 left
  `snapshot.rs` reporting `app_id` as the title, with a TODO.)
- Title policy stays pure and unit-tested, like the rest of E0's decisions.

### Non-Goals

- **The iced-0.14 path** (`iced_fuchsia` / `hello_world_app`). It has its own
  window shim, not winit. Nothing in the WM or the FIDL is path-specific, so
  it can adopt the same one-way call later with no server change.
- **Per-window titles for multi-toplevel apps.** `SetTitle` is keyed by
  `view_ref_koid`, so it already works when W4 lands, but no app has a second
  toplevel today.
- **Title-based policy** (window rules matching on title).
- **A WM-side `AnnotationController` watch.** See §3.3.

## 2. Architecture & Topology

```
  a libcosmic app
        | core.set_header_title("...")        -- the ONE app-facing call
        v
  libcosmic Core::set_header_title            [fork: forks/libcosmic]
        | writes Core::window.header_title  (the in-app header bar)
        | and, on Fuchsia, Core::title      (the window title)   <-- 3.0
        v
  Cosmic::title() -> iced winit shell: window/state.rs::synchronize()
        |   -- edge-triggered: calls set_title only when the title changed
        v
  winit-fuchsia Window::set_title             [fork: winit_cosmic/winit-fuchsia]
        | FuchsiaCallbacks::set_title  (new)
        v
  winit_fuchsia_runtime  Message::SetTitle    [app's FIDL worker thread]
        | camellia.window/WindowSelf.SetTitle(koid, title)   -- one-way
        v
  camellia_wm  MessageInternal::WindowSetTitle
        | wm::sanitize_client_title  (pure, tested)
        | ChildView::client_title = Some(..)   -- or pending_titles, if the
        |                                         view_ref has not resolved yet
        v
  layout_tiles -> reconcile_chrome_tiles
        | render::chrome_diff::retitled  -- one changed title, one re-rastered tile
        v
  chrome tile raster (C1 render::title_text)   +   E0 snapshot title
```

Nothing new is spawned or polled. The WM's title cost is unchanged at rest: a
title that does not change does not re-raster, which C1's `retitled` diff
already guarantees.

## 3. Design decisions

### 3.0 `set_header_title` *is* the window title on Fuchsia

The one-line deviation in `forks/libcosmic/src/core.rs`: on Fuchsia,
`Core::set_header_title` also writes `Core::title` for the main window.

On COSMIC the two are separate because the header bar the app draws and the
title the compositor draws come from different places, and a COSMIC app sets
both. On Fuchsia the window title is the only thing that leaves the process —
it is what the WM's chrome draws and what `camellia.window/WindowManager`
reports to a dock — so keeping them separate would mean every Camellia app
making two calls that must never disagree. Apps already call
`set_header_title`; that call now means what it looks like it means.

`set_window_title` still exists and still wins if called afterwards, so an app
that genuinely wants a window title different from its header bar can have
one. Gated `#[cfg(target_os = "fuchsia")]` so the deviation from upstream is
explicit in the source, not just in this document.

### 3.1 Precedence: the client's live title wins

`title_for(tile)` resolves, highest first:

1. `ChildView::client_title` — the last non-empty `SetTitle` from the window.
2. `ChildView::title` — the annotation title C1 captured at `PresentView`
   (`camellia:title` > a human-chosen element `name` > component basename).
3. The component URL's basename.

The client wins because it is the only source that can track *document* state
("main.rs — cosmic-edit"), and because a launcher-set `camellia:title` is still
what shows until the client says otherwise — a launcher that names a window and
an app that renames itself are not in conflict, they are in sequence. Clearing
the title (`SetTitle` with an empty or all-whitespace string) drops
`client_title` back to `None`, so the annotation title returns rather than the
chrome going blank. This is why `client_title` is a separate field and not an
overwrite of `title`: an overwrite could not be undone.

### 3.2 The koid race is handled the way `RegisterPreferredGeometry` handles it

An app can call `SetTitle` before the WM's `ChildViewWatcher.get_view_ref()`
has resolved that view — a client naturally publishes its title as soon as it
has a window, which races the WM. `WindowSelf`'s other methods reject an
unknown koid (`WatchFocused` closes the channel; `ActivateSelf` logs), but a
*dropped* title is a permanently wrong titlebar, not a missed event. So an
unresolved koid parks in `pending_titles: HashMap<u64, String>` and is applied
in `ReceivedClientViewRef`, exactly like `pending_geometries`. The map is
capped at `MAX_PENDING_TITLES` (32) so a client looping on `SetTitle` with junk
koids cannot grow WM memory without bound; over the cap, the oldest-inserted
entry is dropped, not the new one, because the new one is the more likely
to be real.

### 3.3 No `AnnotationController` watch (yet)

`GraphicalPresenter.PresentView` hands the WM an `AnnotationController`, which
has a `WatchAnnotations` hanging get — the WM currently drops it
(`let _ = annotation_controller`). Watching it would let a *proposer* retitle a
window it launched. That is a real feature, but it is not this bug: the element
itself cannot reach its own `AnnotationController`, so no application title
would ever arrive that way. Deliberately left out to keep one precedence rule
and one channel; recorded as a follow-on in ROADMAP_WM under E6.

### 3.4 The title is sanitized in the WM, not trusted from the wire

`sanitize_client_title` is pure and unit-tested: trims, rejects empty, clamps
to `MAX_TITLE_BYTES` (C1's existing 4 KiB cap) on a char boundary, and strips
control characters — a title reaches both a cosmic-text shaper and a shell's
window list, and `\n` in a titlebar is a rendering bug waiting to happen. FIDL
already caps the wire string at `MAX_TITLE_LENGTH` (512 bytes), so the byte
clamp is belt-and-braces for the `CreateToplevel`/annotation paths that share
the function.

### 3.5 The runtime dedupes, and holds one proxy

iced's `synchronize` is already edge-triggered, but that is iced's contract,
not ours: `winit_fuchsia_runtime` keeps `last_title` and drops an unchanged
title, so a toolkit that re-derives a constant title every frame costs zero
IPC. It holds a single lazily-connected `WindowSelfProxy` rather than
reconnecting per call — unlike the once-per-window
`RegisterPreferredGeometry`, a title can change per keystroke in an editor. A
closed channel drops the proxy so the next title reconnects.

## 4. API & Protocol design

One method on the existing `camellia.window/WindowSelf` — no new protocol, so
the four-FIDL budget in SHELL_ARCHITECTURE §3 is untouched.

```fidl
/// Sets the title of the caller's window, as shown in window-manager chrome
/// and in any shell window list.
///
/// One-way and unacknowledged: a title is soft state, the window manager is
/// free to ignore or clamp it, and a client should never block a repaint on
/// a titlebar. An empty or all-whitespace title clears the client title, and
/// the window falls back to the title its launcher gave it.
strict SetTitle(struct {
    view_ref_koid uint64;
    title string:MAX_TITLE_LENGTH;
});
```

`winit-fuchsia` fork surface (`FuchsiaCallbacks`, additive):

```rust
/// Invoked from `winit_core::window::Window::set_title`. The runtime
/// forwards it to `camellia.window/WindowSelf.SetTitle`.
pub set_title: Arc<dyn Fn(WindowId, &str) + Send + Sync>,
```

WM surface:

```rust
// wm.rs -- pure, unit-tested
pub(crate) fn sanitize_client_title(raw: &str) -> Option<String>;
// snapshot.rs
pub struct WindowMeta { pub component_url: Option<String>, pub attention: bool,
                        pub title: Option<String> }   // new field
```

## 5. Performance Impact Assessment

- **Steady state: zero.** No new task, no poll, no allocation on the frame
  path. A window that never retitles costs one `Option<String>` compare per
  `reconcile_chrome_tiles` — already paid by C1's `retitled`.
- **Per title change:** one one-way FIDL message (no round trip, no wakeup of
  the WM's present loop beyond the normal dirty path), one `String` alloc in
  the WM, one chrome tile raster of `w x title_bar_height`, damage-bounded by
  B2. Titles change on the order of once per document open, not per frame; the
  runtime's `last_title` compare bounds the pathological case (a toolkit
  re-deriving a constant title every frame) to zero IPC, and
  `apply_client_title` makes it free on the server side even if a client
  ignores that.
- **IPC frequency:** one channel per app, already open for `WatchFocused`.

## 6. Security Threat Model & Sandboxing

No manifest change. `WindowSelf` is already routed to applications and is
unprivileged by construction: every method is scoped to a `view_ref_koid` the
caller must already own, and an unknown koid is not actionable. `SetTitle`
adds no new authority — a window can already draw whatever it likes inside
itself, so a lying title is a spoofing surface no larger than the window body.
The two real risks are handled in the WM, not by trusting the client:
unbounded memory (FIDL's 512-byte cap, plus `MAX_PENDING_TITLES`) and control
characters reaching the shaper or a shell's window list
(`sanitize_client_title`).

Titles remain readable only through `WindowManager`, which is routed to shell
components only — an application still cannot enumerate other windows' titles.

## 7. What this leaves open

**A CSD app still needs to publish a title.** libcosmic apps draw their own
titlebars (C6), so they need no *chrome* title — but E0's `WindowManager`
snapshot is how a dock, a window switcher, or an Alt-Tab list learns what a
window is called, and a CSD window is in that list like any other. Today such
a window reports its component basename. `SetTitle` is the right channel for
it when E3/F6 make it matter; what is deferred is only the libcosmic-side
call, not the protocol.

**`camellia_play` is the first intended caller** and does not call this yet.
The WM side is complete and tested; wiring the media element is a separate,
small change on its own schedule.

## 8. Build & QA close-out (2026-08-23)

### 8.1 What landed

| Area | Change |
|---|---|
| `fidl/camellia.window/window.fidl` | `WindowSelf.SetTitle(view_ref_koid, title)`, one-way |
| `camellia_wm/src/window_service.rs` | pump arm -> `MessageInternal::WindowSetTitle` |
| `camellia_wm/src/wm.rs` | `sanitize_client_title` (pure), `MAX_PENDING_TITLES`, `ChildView::client_title`, `pending_titles`, `handle_set_title`, `apply_client_title`, pending apply in `ReceivedClientViewRef`, `window_meta` title |
| `camellia_wm/src/viewport.rs` | `title_for` prefers the client title |
| `camellia_wm/src/snapshot.rs` | `WindowMeta::title`; `build_windows` stops reporting `app_id` as the title |
| `shell_probe/src/main.rs` | log `title=` so the snapshot field is observable on device |
| `forks/libcosmic/src/core.rs` | **out-of-tree:** `set_header_title` also sets the window title on Fuchsia (§3.0) |
| `forks/winit_cosmic/winit-fuchsia/{lib,window}.rs` | **out-of-tree:** `FuchsiaCallbacks::set_title`, invoked from `Window::set_title` and from a non-empty attribute title |
| `winit_fuchsia_runtime/src/lib.rs` | `Message::SetTitle`, deduped, one held `WindowSelfProxy` |

Both fork changes are blessed: `third_party_patches/forks/` copies updated and
`patches/libcosmic-fuchsia.patch` + `patches/winit-fuchsia.patch` regenerated
(the regenerated diffs contain the new hunks and nothing else). No
`Cargo.toml` change, so **no `fx update-rustc-third-party` and no license or
vendoring gates** — the two forks were already in the build graph.

Three new tests; **287/287 green** on FEMU (`fx test camellia_wm_tests`).

### 8.2 QA on FEMU — end to end

Session restart -> launch `cosmic_gallery_app` (unchanged: it still only calls
`core.set_header_title`) -> `camellia_shell_probe`:

```
[cosmic_gallery_app] INFO: Published window title: "Camellia DE Gallery App"
[camellia_wm]        INFO: SetTitle: view_ref_koid 2074790 not resolved yet; holding title
[camellia_shell_probe] INFO:   id=Some(1) title=Some("Camellia DE Gallery App")
                                app_id=Some("cosmic_gallery_app") ...
```

and the WM chrome titlebar reads **Camellia DE Gallery App** in a screenshot.

Worth noting what the middle line is: the koid race in §3.2 **fired on the
very first device run**, and the parking path is why the title is on screen
rather than lost. A design that had rejected the unknown koid the way
`WatchFocused` does would have shipped looking correct in unit tests and wrong
on device.

**Not yet exercised on device:** a title that *changes* after start-up. It is
the same `handle_set_title` -> `apply_client_title` path (unit-tested, and the
parked case above already drove `apply_client_title` once), but no Camellia app
retitles itself at runtime today. The first app that does — an editor with a
document name — is the real test.

### 8.3 `camellia_play` is the first non-COSMIC caller (and had to grow a view)

Originally recorded here as blocked: `camellia_play` handed the session's
`ViewCreationToken` straight to the C++ `camellia-media-player`, so the *media
service* owned the `ViewRef` and the Rust element had no koid to address
`WindowSelf` with. The two ways out were widening
`camellia.media.playback` so the player returns its koid, or making
`camellia_play` the compositor parent. The FIDL is a fork of the legacy
mediaplayer's and not ours to change, so it is the second:

```text
  camellia_wm --- viewport ---> camellia_play's view  (ViewRef -> koid -> SetTitle)
                                     |
                                     +-- viewport ---> media player's view (video)
```

`camellia_play` now owns a Flatland session with exactly two transforms and no
image of its own, forwards `ParentViewportWatcher` layout down to the nested
viewport, and publishes `"Camellia Play"`. `camellia.media.playback` is
untouched — the player still just receives a `ViewCreationToken`. The full
rationale lives in comments at the top of `camellia_play/src/main.rs` rather
than in a design doc.

**Verified on FEMU 2026-08-23:** chrome titlebar reads *Camellia Play*,
`camellia_shell_probe` reports `title=Some("Camellia Play")`, video renders
through the nested view, and the initial 640x480 -> 1140x614 layout change is
forwarded so the video fills the window.

**Known limitation, deliberate:** pointer input does not reach the player. The
WM's G4 injector targets its *direct* children with `EXCLUSIVE_TARGET`, so
events land in `camellia_play`'s view, which requests no `MouseSource`.
Playback starts on launch and has no on-screen controls, so nothing is lost;
if the player grows click targets, `camellia_play` has to re-inject one hop
down.
