# B12a — Detach parked windows from the scene graph

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic B remainder, **B12a**. Client
half: ROADMAP_LIBCOSMIC.md **B12b** (pump + sysmem release) — B12a is what
makes B12b's signal exist at all.

## 1. Goals & Non-Goals

**Goals**

- Parked windows (minimized A6, inactive-workspace A9) are **detached** from
  the scene graph instead of translated off-screen, so their clients observe
  `ParentViewportStatus::DISCONNECTED_FROM_DISPLAY` (verified: the enum has
  only CONNECTED/DISCONNECTED — parent_viewport_watcher.fidl:140 — and only
  actual detachment flips it) and can park themselves (B12b).
- Reattach on restore/switch is instant, z-ordered per A7, flash-free —
  preserving A9's "windows reappear instantly, apps keep running" property.

**Non-Goals**

- No occlusion-based parking (no Flatland occlusion query; geometric
  inference is fragile — rejected in the roadmap entry). No viewport/channel
  teardown — the viewport, Flatland connection, ViewRef, and keyboard
  listener registration all stay alive; **only the transform edge is cut**.

## 2. Architecture

The mechanism already exists: `viewport.rs` detaches/reattaches child
transforms to realize z-order (verified `remove_child`/`add_child`,
viewport.rs:248-262). B12a changes the *parking sweep* in `layout_tiles`
(wm.rs ~893, today `set_translation` off-screen) to use the same edge:

```
layout_tiles(arrangement):
  visible = arrangement ids (active workspace, non-minimized)
  for each tile:
    want_attached = visible.contains(tile)
    if want_attached != tile.attached:          // NEW per-tile bool
      attach → included in the existing z-order reattach pass
               (body, title, frame transforms as one unit)
      detach → remove_child(viewports_transform, tile roots)
               [tile state, viewport, buffers untouched]
  hit regions / focus: recomputed from visible set (already the case —
  focus never rests on a parked window: A6 minimize and A9 switch both
  hand focus off first, verified behavior + tests)
```

**Ordering invariant:** the A7 stacking pass already rebuilds attachment
order bottom-to-top for the visible set; detached tiles are simply absent
from it. Reattach participates in the next stacking pass — no new ordering
code, one shared path (this is the main simplification vs off-screen
parking, which had to keep parked tiles *in* the order pass).

**First-frame-back:** the client kept its last-presented content; Flatland
re-shows it immediately on attach (content is retained — same reason A9's
instant reappear works today). If B12b released buffers while parked, its
reconnect path re-presents before the user can perceive staleness (B12b's
acceptance covers that half).

## 3. Design decisions

1. **Cut the edge, keep everything else** — smallest state change that flips
   the platform signal; zero new lifecycle risk (channel/ViewRef unchanged —
   keyboard interposer registration keyed by koid is untouched, verified
   keyboard.rs listener map is koid-keyed, not attachment-dependent).
2. **`attached` is derived-checked:** a debug assertion recomputes it from
   the arrangement each pass (drift = bug, fail loudly in tests).
3. **The chrome parking sweep** (title tiles / frame transforms of parked
   windows) detaches with its window as one unit — replacing today's
   off-screen chrome translation too.

## 4. API & Protocol / 6. Security

No FIDL, no manifest change, no capability change. The client-visible
"protocol" is the existing Flatland status watcher semantics.

## 5. Performance Impact Assessment

- Park/unpark: O(1) Flatland calls per window (remove_child/add_child + the
  normal stacking pass), coalesced under B4's present. Cheaper than today's
  parked path (no translation bookkeeping for invisible windows).
- Scenic-side win: detached subtrees leave the render DAG entirely.
- Client-side win is B12b's (0 presents/s + freed sysmem) — enabled here.

## 7. Automated testing instructions

Unit (`--test-filter park`):

1. Sweep diff: pure function (previous attached-set, arrangement) →
   {attach, detach} sets — table tests for minimize, restore, workspace
   switch both directions, move-window-to-workspace, and close-while-parked.
2. Invariant property test: random A6/A9 op sequences — `attached` set
   always equals the arrangement's visible set afterwards; no id ever in
   both attach and detach; focused id always attached.
3. Ordering: reattached window lands at its A7-correct band position
   (extends the existing stacking tests with a park/unpark cycle).
4. Regression pin: existing A9 tests (geometry/state preserved across
   switch) must pass unmodified — parking mechanism is invisible to the
   layout model.

On-FEMU QA (extends the camellia_wm/README checklist):

1. A9 checklist step 9 verbatim (switch away/back — instant, geometry
   intact); A6 step 7 (minimize/restore).
2. With a B12b-instrumented client (or `ffx log` on the runtime): switching
   away logs the DISCONNECTED status within one frame; back logs CONNECTED
   and a present.
3. Close a window while it is parked on another workspace → no orphaned
   Flatland resources, no error logs (A5 loop re-run on a parked target).
4. `ffx inspect` (B7 `windows` snapshot) still reports parked windows in
   `tiles`/`minimized` counts (model unchanged — only the scene edge moved).

---

# 8. Build design (2026-08-31) — what the original design missed

Three things were checked before writing code, per the project's rule that a
design's premises are verified first. Two of them changed the plan.

## 8.1 The platform premise holds, and here is where

`LinkSystem::UpdateLinkWatchers` (`link_system.cc:216-229`) computes each
child's `ParentViewportStatus` as *"is the child's transform handle present in
the **global topology**"* — the set of handles reachable from the display root.
So the status is exactly reachability, and cutting the frame's edge to
`viewports_transform` flips it. Nothing else in Flatland does: an off-screen
translation, a zero opacity and a zero-size clip all leave the handle in the
topology, which is why A6/A9 parking has always been invisible to the client.

## 8.2 `RemoveChild` on a detached child is **session-fatal**

This is the correction that shaped the implementation. D5 §9.1 already paid for
it once: a `RemoveChild` naming a child that is not attached makes Scenic log
`connection between parent N and child M not found` and answer
`kBadOperation` by **closing the whole Flatland session** — every window on the
desktop dies. The Rust `let _ =` on the call does not help; the error is
server-side.

B12a introduces the first state in which a window frame can be *legitimately*
detached, so every existing `remove_child` of a frame becomes a hazard:

- `layout_tiles`'s z-order pass removes and re-adds every child in `order`.
- `remove_tile` detaches a dismissed window's frame.

Both are now guarded by an `attached` flag cached on `WindowFrame`, the same
"cached applied state, so the setter is a no-op when unchanged" pattern every
other frame property already follows (C5a). The flag is the single truth for
whether the edge exists; `attach`/`detach` are idempotent.

## 8.3 The attach set is **narrower** than `on_screen_ids`

The design said "detach what is not visible", and the natural reading is that
attachment is the complement of the park sweep — i.e. `on_screen_ids`. That is
wrong in one case, and it is a case that exists today: **closing a minimized
window**. `dismiss_tile_by_id` starts a `Closing` transition on a window that is
already parked, and `Closing` `defers_teardown`, so the window is in
`on_screen_ids` while having nothing on screen. Attaching it would reconnect a
client for the length of a fade nobody can see.

So B12a uses two predicates, deliberately not each other's complement:

| | set |
|---|---|
| **attach** | `placements` + transitions that `defers_park()` — exactly the reorder's `order` list |
| **detach** | complement of `on_screen_ids` — exactly today's park sweep |

A window that is on screen only by `defers_teardown` is in neither: it keeps the
attachment state it had. A visible window fading out stays attached; a parked one
stays detached. That also gives the ordering invariant the reorder needs for
free: **everything in `order` is attached before the reorder runs**, so its
`remove_child` sweep can never name a detached child.

## 8.4 The off-screen translation stays

`Frame::park`'s `PARKED_POSITION` is **kept**, not replaced. It costs one
no-op-guarded call, and it is what makes §8.3's third case safe: a detached
window that some future path re-attaches without laying out is off-screen rather
than at the origin. Detachment is the mechanism that flips the client's status;
the translation is the belt.

## 8.5 D5 (the workspace swipe) is unaffected, by construction

The swipe was the risk this task had to clear, and it needed no code:

- A **leaving** window has a live `WorkspaceLeave`, which `defers_park()`, so it
  is in the attach set for the whole swipe and detaches only in
  `complete_transition` — the same place it already parked.
- An **entering** window is in `placements` from the first frame of the switch,
  so it attaches at the *start* of the slide. Its client sees `CONNECTED` with a
  whole 250 ms animation in which to rebuild and repaint (B12b), most of which
  it spends off the edge of the screen. **The swipe is B12b's cover for its own
  reconnect cost**, which is the strongest argument for doing these two tasks
  together.
- The **reversal** case (D5 §9.1: switch away and straight back mid-swipe) gives
  a window both a live `WorkspaceLeave` and a place in `placements`. It is in the
  attach set twice over and `attach` is idempotent, so it stays attached and the
  `order`-contains-each-window-at-most-once invariant is untouched.

## 8.6 A live switch, because it is a behaviour change

`[layout] detach_parked` (default **true**, live-reloadable) gates the whole
mechanism. Off, the sweep attaches everything and parks by translation exactly
as before, which makes the A9/A6/D5 behaviour A/B-able on a running desktop —
the same lever `[layout] live_resize` gives B11. It is a `[layout]` key, so a
pre-B12a `/data/camellia.toml` simply defaults it; and since the default is
`true`, an existing config file gets the new behaviour without being deleted.

## 8.7 Observability

`root/render/windows_detached` — the number of window frames currently cut from
the scene graph. It must equal `tiles - (on-screen windows)`, and its correctness
condition is the one the design's property test states: it moves on a workspace
switch and a minimize, and on nothing else.

---

# 9. First FEMU pass (2026-08-31) — the counters were right and the pointer was not

Operator pass with three windows: workspace switch away and back, minimize and
restore, `windows_detached` correct at 3, 0, 1, 0 throughout, and the client half
parking and releasing on cue. One defect, and it is the interesting kind.

## 9.1 Injecting into a detached window closes the injector channel

```
scenic ERROR: Inject() called with Context (koid: 47580) and Target (koid: 53176)
              making an invalid hierarchy.
scenic ERROR: Injector : CloseChannel called with epitaph: -20
```

...14 ms after a park, and afterwards the gallery took no mouse input at all
while the keyboard still worked.

**The mechanism.** G4's router keeps an `open_stream` naming the window the
pointer is currently inside. Park that window and the next sample routes
elsewhere, which emits a farewell `InjectAction::Remove` addressed to it — so
the *first* thing that happens after a detach is an `Inject()` naming a target
that has just left the injector's context hierarchy. Scenic treats that as a
protocol error and closes the device channel.

**Two pieces of code said the right thing and did the wrong one**, both written
when a parked window was still in the scene graph:

- `layout_tiles` calls `interposer.retain_live(&live)` under a comment that reads
  *"so a closed **or parked** window never leaves a registered device behind"* —
  and passed `self.tiles.keys()`, every window there is. It now passes **the
  windows whose frames are attached**, which is what "injectable" has always
  meant and can now be said directly. That makes `apply`'s existing "no device,
  no goodbye" guard fire for the illegal `Remove` instead of it being sent.
- `Router::forget`'s contract says the returned action *"must still be attempted
  so a live client is not left mid-stream"*. For a detached window that action
  **is** the illegal call, so the park sweep forgets the window and discards it.

This is the same shape as B16c §7 and E1's fullscreen bug: *correct code whose
meaning a new mechanism changed*. B12a decouples "the window exists" from "the
window is in the scene graph", so every predicate that conflated them has to be
re-read as one or the other.

## 9.2 The failure was permanent, and that is a second bug (predating B12a)

Scenic closing the device is survivable: the next `inject_events` fails, the
runtime drops the device and re-registers. But the **router's** stream state is
not reset, so it goes on emitting `Change` — into a brand-new device that has
never seen an `Add`. A `Change`-only stream is not one Scenic delivers, so the
window stayed pointer-dead for as long as the pointer stayed inside it, which is
exactly as long as anyone would be trying to click it.

`Injector::apply` now **returns the windows whose injection failed** and the two
call sites forget them, so the replacement device is opened with an `Add`. The
bug is older than B12a — any inject error had it — but nothing before B12a
produced inject errors, so it had never been reachable.

**Standing lesson: an error path that drops a resource must also drop the state
that describes it.** Re-creating the resource is not recovery if the caller's
model of it survived.

## 9.3 The gauge was stale, in exactly the place D2 warned about

Second FEMU pass: the client reported itself parked and released
(`state = 2`, `pool_size = 0`, presents frozen) while `windows_detached` still
read **0**. The mechanism was working; the counter was describing an older frame.

`windows_detached` was computed at the end of `layout_tiles`, on the assumption
that a layout pass is what parks a window. It is not, for the two kinds that
matter here: a window that **`defers_park`** -- D2's `Minimizing` and D5's
`WorkspaceLeave` -- is deliberately left alone by the layout's sweep and detaches
later, in `complete_transition`, when its animation ends. **No layout follows
that.** So on every route the operator would actually use, the gauge was computed
one park too early.

Moved to the message loop's post-handler point, beside `notify_observers` and
`check_liveness`, under the same argument those two carry: *this is the one place
guaranteed to run after every mutation, so no future path can forget it.* It is
now derived from the frames themselves rather than from the sweep's plan, which
also means it cannot disagree with what Flatland was told.

Worth naming as the pattern: **a property that a park-deferring transition can
change must not be computed only by the layout**, because the whole point of
deferring the park is that the layout has stopped describing the window. That is
D2 §10.1 (z-order), D3b (ring and shadow) and now this, in a fourth property.

## 9.4 Both of those were one bug, and the fix is one function

§9.1 and §9.3 were treated as two defects. They are not: **the layout's detach
path did follow-up work that the transition's detach path did not**, and each
missing piece surfaced separately.

There are two places a window is cut out of the scene graph, and they are
different kinds of place:

- `layout_tiles`, for a window the layout has stopped listing;
- `complete_transition`, for a window that **`defers_park`** -- D2's minimize,
  D5's `WorkspaceLeave` -- at the end of its animation, **with no layout
  following it**, because B4 means an idle desktop runs no further passes.

So on every route a person actually uses, the second path is the one that runs,
and it was doing only half the work: it detached the frame and left the injector
device registered, the router's stream open, and the gauge stale. The injector
half is what came back in the third FEMU pass as an illegal `Inject()` **fifteen
seconds after a minimize** -- the delay being simply how long it took the
operator to move the mouse.

`CamelliaWm::detach_window` is now the one owner: it detaches the frame,
unregisters the pointer device, forgets the router's stream (discarding its
farewell `Remove`, which is the illegal call) and forgets the hover state. Both
sites call it. `retain_live` stays, demoted to a reconciler for anything neither
path knows about, and the gauge stays at the message loop's post-mutation point.

C6c's rule, which this is the third instance of: **when two paths drive one verb,
they call one function rather than each repeating its body.** The tell was
available before either symptom -- the layout path had grown three follow-up
statements and the transition path had one.

---

# 10. Close-out (2026-08-31) — DONE, QA'd on FEMU

Operator pass with three windows across three workspaces, plus `camellia_play`.
**Verified:** `windows_detached` tracks every route — 3 on a workspace switch, 1
on a minimize, 0 on the way back, settling *after* the animation completes rather
than at the keypress, which is correct and visible at `duration_scale = 5.0`;
clients observe `DISCONNECTED` and park within a frame; restore and switch-back
reattach with correct z-order; D5's swipe is unchanged in both directions,
including the reversal case; the mouse works over every window before and after a
park; the ten-flip debounce check and an extended workspace-navigation soak
both ran clean -- no crash, no stranded window, no release churn.

## 10.1 What the design got right

The mechanism itself was one line of intent and needed no new machinery: the
z-order reorder already detaches and reattaches children, and the park sweep
already existed. **Everything that cost time was second-order** — not "does
cutting the edge work" but "what else believed the window was in the tree".

## 10.2 The three FEMU rounds, in one sentence each

1. §9.1 — the pointer injector: `Inject()` naming a detached target closes the
   device channel, and the router's farewell `Remove` is exactly that call.
2. §9.2 — dropping a device without dropping the router's stream state left the
   replacement device fed `Change` with no `Add`, so the failure was permanent
   rather than one lost sample.
3. §9.3 / §9.4 — the gauge, and then the injector again, both because
   **`complete_transition` is a detach site with no layout after it** and the
   follow-up work lived only in the layout path.

Rounds 1 and 3 are the same bug seen from two sides; §9.4 is the fix that ends
both.

## 10.3 The transferable half

**B12a decouples "the window exists" from "the window is in the scene graph",
and every predicate that conflated them has to be re-read as one or the other.**
Two of them were already *written* for the new meaning — `retain_live`'s comment
said "or parked", `Router::forget`'s contract said "a live client" — and only
their code was written for the old one. A comment that describes an intention the
code does not implement is not documentation; it is a bug with a note attached.

The second, narrower lesson is about where a verb lives: **a park-deferring
transition parks the window somewhere the layout never runs**, so anything the
layout does *because* a window parked belongs in the shared function, not in
`layout_tiles`. That is the fourth property to learn it (D2 §10.1 z-order, D3b
ring and shadow, the gauge, the injector).

## 10.4 A third injector defect, and the same sentence fixes it

Found on the launch path after §9.4 landed:

```
Inject() called with invalid event stream: invalid-start, ptr-id: 0,
    stream-event-count: 0, phase: 2
Injector : CloseChannel called with epitaph: -20
```

`phase: 2` is `CHANGE`, and `stream-event-count: 0` says it was the **first
event the device had ever seen**. Scenic requires a stream to open with `ADD`
and closes the channel otherwise.

**The router had an open stream for a window whose `Add` was never delivered.**
`Injector::apply` registers a device lazily, and when the window's `ViewRef` has
not resolved yet it undoes the ledger entry and drops the sample — under a
comment saying, correctly, that dropping it is right because the window is not
on screen either. What is *not* right is that the router was never told: it had
already recorded `open_stream = Some(id)`, so the next sample emitted `Change`,
by which time the view ref had resolved, the device registered, and the very
first event it received was the illegal one. A brand-new window, every time the
pointer happened to be over where it appeared.

§9.2 had already written the sentence this needs — *an error path that drops a
resource must also drop the state that describes it* — and applied it to one of
the three ways an action can go undelivered. `apply` now reports all three (view
ref unresolved, registration failed, write failed), and `retain_live` reports the
devices it drops as a reconciler, for the same reason.

**Worth carrying:** the first version of this fix keyed the report on *failure*,
which felt like the natural word, and "the view ref has not resolved yet" is not
a failure — it is the expected case on every window's first frames. The predicate
that matters is **"was this action delivered?"**, and naming the return value
that is what makes the third case obviously belong.

## 11. Amendment (2026-10-23): a window awaiting its first layout was detached forever

**Symptom.** The Settings window never appeared. `camellia_settings_app`
started, declared its decorations, sent its preferred geometry and published
its title, then never got a first layout ("Resizing surface" never logged).
The WM rejected its `WatchFocused` / `WatchState` until the app gave up after
10 s. The same client launched with `ffx session add` worked every time, and
`dock_click` failed about one run in five with the same shape: the app
launched from the dock never appeared.

**Cause.** `attachment_plan` attaches a frame only if it is in the layout's
placements or a park-deferring transition. `create_child_tile` attaches every
new frame (parked off-screen by translation) **before** the window enters the
layout, because it cannot be laid out until its view resolves and it has a
size. But if *any* layout pass ran in that gap, the new frame was in neither
set and was detached. Flatland links a viewport only once it is reachable from
the root (E4's finding), so the detached viewport never linked, its view
never resolved, and it never entered the layout: a permanent deadlock.

Opening Settings from the launcher makes the gap certain, because hiding the
launcher runs a layout pass about 250 ms later. A dock click did the same
some of the time. A shell-side `ffx session add` usually ran no layout in the
~140 ms before resolution, which is why every other test passed.

**How it was isolated.**
1. Bisecting the Settings app's sources to the previous commit failed
   identically, so it was not the app.
2. The client logs of a working and a stuck app were identical up to the
   first layout.
3. The WM's `root/render/windows_detached = 1` with exactly one invisible
   window.
4. Setting `layout.detach_parked = false` **live** resolved the stuck window
   on the spot.

**Fix.** `attachment_plan` takes a fourth set, `awaiting_layout`: every window
frame whose tile is not in the layout model and is not closing. Those are
always attached and never detached. The exclusion matters: a closing window
also leaves the model, and §8.3's rule (it keeps whatever attachment it had)
must survive. A unit test states the defect (without the set, the new frame
is detached) and the heal (a frame detached before the fix is re-attached).

**Verified on FEMU.**
- Settings opened from the launcher three times out of three.
- `windows_detached = 0`.
- `dock_click` passed 8 of 8.
- `run_all.py` GREEN.

**Lesson.** §9.4's sentence again, in a new place: a window has more states
than "placed" and "hidden". "Not placed *yet*" is a third, and the parking
rule had no word for it. The `ffx session add` path never exercised it, which
is why the whole suite was green over it.
