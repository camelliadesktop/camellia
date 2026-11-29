# E0 — `camellia.window` FIDL: window/workspace info, control & self-requests

**Status (2026-07-30): DONE — all four phases of
[DEVELOPMENT_RECIPE.md](../DEVELOPMENT_RECIPE.md) complete.** The protocol,
the WM implementation, the routing, and the runtime wiring build clean;
`fx test camellia_wm_tests` passes **186/186** (29 new); and the FEMU QA of
§6.6 passed in full, including the A11/M4 typing acceptance that E0 exists
to unblock. Results and the log evidence are in §6.6.

**§2–§6 describe the implementation as it stands**, not the pre-build
proposal: they were rewritten at close-out to match the code, so they can be
read as the current spec. §7 records what changed relative to the original
design and why, plus what is still owed.

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic E, **E0**. The one substantial
protocol design in the project — it gates E3 (dock), F6 (applets), and
carries the cooperative features (programmatic activation, multi-window
spawn, future cursor shape). Depends: A5, A6, A9 (all done). **Extends the
existing library**
(`fidl/camellia.window/window.fidl`, today just `WindowGeometryRegistry` —
verified), keeping the four-shell-protocol budget.

## 1. Goals & Non-Goals

**Goals**

- Give shell components what COSMIC gets from cosmic-protocols
  `toplevel-info`/`toplevel-management`/`workspace`: enumerate toplevels
  (title, app-id, state, workspace, focus), control them
  (activate/close/minimize), observe changes via hanging-get.
- Give cooperating apps their **self-request** surface: `ActivateSelf`
  (advisory programmatic activation — the `xdg_activation_v1` analogue),
  window-state requests (fullscreen/minimize/restore), and the
  **cooperative multi-window spawn** (A8/W4: request a new toplevel,
  receive a `ViewCreationToken`).
- Give every app the **`WatchFocused`** signal (A11/M4) — the hard gate on
  cosmic-edit, and the one part of E0 nothing else in the roadmap can
  supply.
- **Privilege split by protocol, enforced by routing** (the project's
  security-by-construction rule): control/observation is a *shell*
  capability; self-requests are an *app* capability; geometry registration
  (existing) stays app-facing.

**Non-Goals**

- No shell-surface registration (struts/anchors/layers) yet — that is E6's
  v2 addition to this same library; E1 ships strut config from TOML first.
  No theme/notification/clipboard content (their own protocols). No
  `SetCursorShape` yet (G4 reserved it here; added when A11/text apps
  demand it). No pixel access ever.
- **`ActivateSelf` is not the click-to-raise mechanism.** Body-click-to-raise
  belongs to the WM (see §1.1); E0 wires it cooperatively only as an interim
  path.

## 1.1 Relationship to G4 — what the pointer interposer does and does not obsolete

Recorded because it is the obvious question and the answer shapes the
protocol ([g4_wm_cursor.md](g4_wm_cursor.md) §2 states the same conclusion
from the other side).

> **Resolved 2026-08-22 — G4 shipped, and this section held.** The interposer
> landed on its primary path, and G4.2 **deleted** the
> `pointer-down -> ActivateSelf(koid)` call site in
> `winit_fuchsia_runtime/src/input.rs` (along with its lazily-opened
> `WindowSelf` channel). `ActivateSelf` itself is **unchanged and still
> served**: it remains the verb for activation with no pointer behind it —
> single-instance relaunch, notification click-through, job completion, and
> **touch**, which G4 deliberately does not interpose. Body-click-to-raise is
> now WM-side and universal, including for clients that will never call this
> protocol. Results: [g4_wm_cursor.md](g4_wm_cursor.md) §8.3.

G4's interposer gives the WM every pointer event, so the WM resolves
pointer-down → target tile itself. That is strictly better than asking the
app: it is **unforgeable**, **universal** (works for Chromium, carnelian,
any non-cooperating client — none of which will ever call `ActivateSelf`),
and **correctly ordered** (the WM raises *then* injects, instead of the app
being clicked, doing a FIDL round-trip, and the raise landing frames later).
So G4.2 does obsolete the *click* path, and the runtime call site is deleted
there.

It does not obsolete the verb. The two features move information in opposite
directions: **G4 gives the WM its input** (where the pointer is, therefore
what to raise); **E0 gives the app its output** (`WatchFocused` — the app
learning it is focused, which cursor ownership cannot supply). And four
activation cases have no pointer event behind them at all:

1. **Programmatic self-activation** — single-instance relaunch ("already
   running, bring it forward"), notification click-through, a long job
   finishing, a modal child wanting the front.
2. **Touch/stylus** — G4 §2 S3 explicitly scopes touch out of the overlay or
   leaves it on the existing pump; a touch-only raise would have no path.
3. **The G4 fallback path** — G4 is spike-gated (S0–S5) and depends on C7 and
   D7, neither started. If the spike fails, `scene_manager` keeps input
   routing, the WM still never sees body pointer events, and the cooperative
   request is the *only* raise. E0 must not make A7's deferred acceptance
   hostage to an unrun spike.
4. **Test/automation** — driving activation without synthesizing input.

This is the standard split, not redundancy: Wayland keeps `xdg_activation_v1`
alongside compositor-side click-to-raise (our vendored winit already speaks
it — `third_party_patches/forks/winit_cosmic/winit-wayland/src/types/xdg_activation.rs`),
X11 keeps `_NET_ACTIVE_WINDOW`. Both exist precisely because the request path
is forgeable and the click path is not. Keeping them separate also *improves*
security posture: once G4 lands and the unforgeable path serves the common
case, `ActivateSelf` can be policy-gated hard (§5) without hurting usability
— impossible while it is the only way any window gets raised.

## 2. Protocol design (as shipped)

Three protocols in the existing library — split *by client class*, so
`.cml` routing is the privilege boundary. The shape below is the shipped
`fidl/camellia.window/window.fidl`, abbreviated (the file carries the full
doc comments; nothing here contradicts it):

```fidl
library camellia.window;

using fuchsia.element;
using fuchsia.ui.views;

const MAX_WINDOWS uint32 = 128;
const MAX_WORKSPACES uint32 = 64;
const MAX_TITLE_LENGTH uint32 = 512;
const MAX_APP_ID_LENGTH uint32 = 256;
const MAX_TOPLEVEL_ANNOTATIONS uint32 = 16;

// ── shared types ────────────────────────────────────────────────
// Mirrors A6. SNAPPED deliberately carries no edge/fraction: which edge and
// how far are WM policy, not client-relevant state.
type WindowState = flexible enum {
    NORMAL = 1; MINIMIZED = 2; MAXIMIZED = 3; FULLSCREEN = 4; SNAPPED = 5;
};
type Decorations = flexible enum { SSD = 1; CSD = 2; };  // C6 mirror

type WindowInfo = table {
    1: id uint64;            // WM-assigned, stable for the toplevel's life,
                             // never reused; 0 is never a valid window
    2: title string:MAX_TITLE_LENGTH;    // C1's source
    3: app_id string:MAX_APP_ID_LENGTH;  // component URL leaf
    4: state WindowState;
    5: workspace uint32;
    6: focused bool;         // at most one per snapshot
    7: decorations Decorations;
    8: attention bool;       // a declined ActivateSelf (§5); cleared on focus
};
type WorkspacesInfo = table {
    1: count uint32;
    2: active uint32;
    3: occupancy vector<uint32>:MAX_WORKSPACES;  // windows per workspace
};

// ── shell-only (privileged): observe + control ──────────────────
@discoverable
closed protocol WindowManager {
    // Hanging-get snapshot pattern (fuchsia.element-style): first call on a
    // connection returns immediately; later calls block until the snapshot
    // differs from the one THIS connection last received. A second
    // concurrent call closes the channel.
    //
    // Order: bottom-to-top in stacking order, inactive workspaces (by index)
    // before the active one, minimized windows trailing the mapped ones.
    // Over MAX_WINDOWS, the lowest-sorting are dropped — so the topmost
    // MAX_WINDOWS, and everything the user is looking at, always survive.
    strict WatchWindows() -> (struct {
        windows vector<WindowInfo>:MAX_WINDOWS; });
    strict WatchWorkspaces() -> (struct { info WorkspacesInfo; });
    strict Activate(struct { id uint64; }) -> ();   // focus + raise +
        // unminimize + switch to its workspace. Unknown ids ignored.
    strict Close(struct { id uint64; }) -> ();      // D2 close path
    strict Minimize(struct { id uint64; }) -> ();
    strict SwitchWorkspace(struct { index uint32; }) -> ();
};

type CreateToplevelError = flexible enum {
    NOT_A_WINDOW = 1; LIMIT_EXCEEDED = 2;
};

// ── app-facing: self-requests (unprivileged) ────────────────────
@discoverable
closed protocol WindowSelf {
    // Identity: koid of the caller's ViewRef — same convention the
    // geometry registry already uses (verified); the WM validates the
    // koid belongs to a live tile before acting.
    // Programmatic activation (the xdg_activation_v1 analogue), ADVISORY:
    // the WM MAY decline and instead set WindowInfo.attention (§5), so a
    // shell can highlight the window without focus moving under the user's
    // hands. This is NOT the click-to-raise path -- that is WM-side pointer
    // hit resolution (G4.2); see §1.1. Callers with no pointer event behind
    // them: single-instance relaunch, notification click-through, job
    // completion, modal child.
    strict ActivateSelf(struct { view_ref_koid uint64; });
    // Advisory. Idempotent, NOT a toggle: a request for the state the window
    // is already in is a no-op. SNAPPED is always ignored.
    strict RequestState(struct { view_ref_koid uint64;
                                 state WindowState; });
    // A11/M4: the app's ONLY way to learn it is the active window.
    // Hanging-get: first call returns the current value, later calls block
    // until it changes. `ViewRefFocused` is dead under the interposer --
    // A11 measured zero notifications for a child view, because the WM's
    // unconditional focus recapture means a child is never the resting
    // focus leaf. Without this, a libcosmic window cannot focus-on-activate
    // and is not typeable until the user clicks a widget inside it.
    // A koid that is not a live window is rejected by CLOSING the channel
    // (see §3 for why, and for the reconnect the runtime does).
    strict WatchFocused(struct { view_ref_koid uint64; })
        -> (struct { focused bool; });
    // Cooperative multi-window (A8 option 1 / W4): WM allocates a
    // viewport + tile, returns the view token for the app's new window.
    strict CreateToplevel(resource struct {
        parent_view_ref_koid uint64;
        annotations vector<fuchsia.element.Annotation>:MAX_TOPLEVEL_ANNOTATIONS;
            // existing element conventions; `camellia:window_state` is read
    }) -> (resource struct {
        view_creation_token fuchsia.ui.views.ViewCreationToken;
        window_id uint64;
    }) error CreateToplevelError;
};

// WindowGeometryRegistry: unchanged (existing, app-facing).
```

Two fields are placeholders until their owning task runs: `title` is the
app id until C1 supplies real titles, and `decorations` is always `SSD`
until C6 detects CSD. Both are marked at their source in
`window_service.rs`.

Design rationale worth recording: **hanging-get over event streams**
(matches platform convention and the A9/E0 "observe changes" acceptance;
slow shell clients self-throttle instead of queueing events); **koid-based
self-identity** (proven by the geometry registry; no per-app tokens
needed); **`Activate` = focus+raise+unminimize** as one verb (what a dock
click means — split verbs invite inconsistent shells); **`RequestState` and
`ActivateSelf` are advisory** (`MAY ignore` documented — the WM stays
authoritative, per the parent-authoritative platform philosophy); limits/caps
on every vector.

`ActivateSelf` stays a distinct verb rather than a `WindowState::ACTIVATED`
variant folded into `RequestState`: activation is not a window state
(a window is activated *and* maximized), and merging the two would put an
ACTIVATED value next to SNAPPED/MINIMIZED in a `WindowInfo.state` field
where it means something different — the confusion is not worth the saved
method.

## 3. Architecture & routing (as built)

`camellia_wm` serves all three protocols on its single-threaded message
loop; watchers are hanging-get responders parked on the loop, the same
pattern as the input3 interposer. Every decision that can be pure, is:

| Module | Contents |
| --- | --- |
| `camellia_wm/src/snapshot.rs` | `WindowIdRegistry`, `build_windows`, `build_workspaces` — ordering, truncation, occupancy, app-id derivation. Pure. |
| `camellia_wm/src/hanging_get.rs` | `HangingGet<T, R>` — the park/unpark state machine, generic over the responder so it is testable with integers. Pure. |
| `camellia_wm/src/self_requests.rs` | `decide_activate_self`, `decide_request_state` — the advisory policy of §5. Pure. |
| `camellia_wm/src/window_service.rs` | FIDL request pumps + `Observers`, the parked-responder registry keyed by `ConnectionId`. |
| `camellia_wm/src/wm.rs` | Message handlers, control verbs, `create_toplevel`, `create_child_tile`. |

Three implementation decisions worth carrying forward:

- **Window ids are assigned, not borrowed.** The layout model keys windows
  by an opaque random `TileId` string, so `WindowIdRegistry` mints the
  `uint64` the protocol promises: lazily, never reused, `0` reserved. A
  shell holding a stale id always gets "unknown window", never a different
  window.
- **Change detection is `PartialEq` on the snapshot, not a generation
  counter.** `notify_observers` runs once per message from the
  `handle_message` funnel — the one place guaranteed to run after every
  mutation, so no future change can forget to notify — and compares the
  freshly built snapshot against what each connection last received. It
  returns on an `is_empty()` check when nobody is watching, and builds only
  the snapshots that have watchers, so an idle system with no shell client
  pays nothing. (This required making the snapshot deterministic: the
  model's id collections are `HashMap`-backed, so the minimized tail is
  sorted by tile id — otherwise a snapshot would reorder itself between
  rebuilds and wake every parked watcher for nothing.)
- **One tile-creation path.** `CreateToplevel` and `PresentView` share
  `CamelliaWm::create_child_tile` (viewport + B3 chrome tile +
  `ChildViewWatcher`), so a cooperatively-spawned toplevel is a first-class
  window — same chrome, lifecycle, stacking — rather than a parallel
  implementation that drifts.

```
camellia_session.cml routing (the privilege boundary):
  WindowManager        → shell components ONLY (E2/E3 panel/dock, F6
                          applets)  — never #elements
  WindowSelf           → #elements (all apps)
  WindowGeometryRegistry → #elements (unchanged)

winit_fuchsia_runtime wiring (the cooperative half):
  pointer-down in client content → ActivateSelf(koid)  [A7 raise]
    *** INTERIM — SUNSET AT G4.2. ***  This call site exists only so A7's
    deferred body-click-to-raise acceptance can close before the G4 spike
    runs, and it only ever works for our own runtime's apps. G4.2 resolves
    the pointer-down target inside the WM and re-injects, so this call is
    DELETED from src/input.rs then (g4_wm_cursor.md 2, G4.2). The FIDL
    method survives for its non-pointer callers -- see 1.1.
  WatchFocused(koid) loop → winit_fuchsia::inject_focus(koid, focused)
    [A11/M4 — REPLACED spawn_focus_pump's ViewRefFocused watch, which A11
     measured as never firing under the interposer. Same injection call,
     different source; the swap stayed local to src/input.rs.]
  winit create_window → CreateToplevel → bootstrap a second Flatland
    view on the returned token (W4's multi-window leg; the runtime side
    lands with W4/A8, not E0 — E0 ships the protocol + WM implementation)
```

**The `WatchFocused` start-up race, and why rejection closes the channel.**
An application connects before the WM's `ChildViewWatcher` has resolved its
`ViewRef`, so the first honest answer to `WatchFocused` is "I do not know
that window". The WM rejects by dropping the responder unreplied, which
closes the channel — a *visible* rejection. The alternatives are both worse:
parking the watcher would hang the client forever, and answering `false`
would let any application learn when someone else's window is focused. The
runtime therefore reconnects, up to `FOCUS_PUMP_MAX_RETRIES` (100) at 100 ms,
then warns and gives up. This is the same drop-the-responder mechanism that
makes a protocol violation close the connection.

## 4. Performance Impact Assessment

- Watch responders: O(windows) table build per *change*, only when a
  watcher is parked — dozens of windows × a few shells = negligible; caps
  bound worst case. Zero cost with no shell clients connected (v1 reality
  until E2).
- `ActivateSelf` adds one FIDL call per body-click — noise. After G4.2 the
  per-click cost is gone entirely (WM-internal hit walk) and the remaining
  callers are human-rate events.

## 5. Security Threat Model & Sandboxing

- The privileged surface (enumerate/control *other* windows — an obvious
  spy/grief vector) is unreachable by apps **by routing**, not by checks:
  `#elements` is never offered `WindowManager`. Verified pattern already
  used for the geometry registry.
- `WindowSelf` is self-scoped: koid must resolve to the caller's own live
  tile (WM-side validation; a forged koid for another window is rejected —
  koids are unguessable-ish but validation doesn't rely on that: future
  hardening can bind the channel to the element at launch, noted for E6).
- `ActivateSelf` is forgeable in the sense that matters — an app can call it
  whenever it likes, so it is a **focus-stealing** vector, not a spying one.
  **v1 policy, as implemented** in `self_requests::decide_activate_self`
  (deliberately loose, because it is the only body raise path until G4.2):

  | Condition | Outcome |
  | --- | --- |
  | koid is not a live window | reject (log, no effect) |
  | an interactive grab is in progress (A1 resize / title-bar drag) | drop |
  | caller is on the active workspace | activate (focus + raise + unminimize) |
  | otherwise | decline, set `WindowInfo.attention` |

  A grab always wins, even over a same-workspace request: pulling focus out
  from under a drag is never what the user asked for. An inactive-workspace
  request never switches workspaces — a window wanting the front is not
  permission to redraw the whole screen.

  `RequestState` shares the first two rows, and additionally ignores a
  request for the state the window is already in (idempotent, not a toggle)
  and any `SNAPPED`/unknown value.

  After G4.2 removes the click traffic, tighten to the standard heuristic —
  honor only within a short window of the caller's last input event or its
  own launch, mark attention otherwise — which is the policy
  `xdg_activation` tokens exist to encode. Because the decision is one pure
  function, that tightening is a policy edit, not a protocol change.
- `CreateToplevel` is rate/count-limited (`LIMIT_EXCEEDED`, default cap
  ~16 toplevels/app) — a fork-bomb of windows is contained.
- Titles/app-ids flow *to* privileged shells only — no app can read
  another's metadata.

## 6. Automated testing (as built)

`fx test camellia_wm_tests` — **186/186, 29 of them E0's**. Run alongside
`fx test winit_fuchsia_runtime_tests` for the runtime half.

1. **FIDL builds:** `fx build` compiles the library; responder and request
   shapes were verified against the generated bindings in
   `out/.../fidling/gen/src/camellia/fidl/camellia.window/` rather than
   assumed.
2. **Pure snapshot** (`snapshot::tests`, 8): ids stable/never-reused/`0`
   reserved; app-id derivation from a component URL; state + workspace +
   focus content; focus on an inactive workspace is *not* reported as
   focused; minimized windows trail the mapped ones deterministically;
   the cap keeps the topmost windows and the active workspace survives
   truncation; occupancy counts minimized windows; and — the one that
   guards the whole notify path — a pure re-derivation compares **equal**
   while focus, state, and workspace changes each compare **unequal**.
3. **Pure hanging-get** (`hanging_get::tests`, 5): first call answers;
   second parks; an identical value does not unpark; a change delivers the
   parked responder; a change while unparked is delivered on the next call
   rather than lost; a second concurrent call is reported as a protocol
   violation with the responder handed back so the caller can close.
4. **Pure advisory policy** (`self_requests::tests`, 6): each row of §5's
   table, including attention-instead-of-workspace-switch and drop-during-
   grab; `RequestState`'s full state matrix; idempotence rather than toggle;
   `SNAPPED` and unknown enum values ignored.
5. **FIDL boundary** (`window_service::tests`, 6, via
   `create_proxy_and_stream`): every `WindowManager` and `WindowSelf` method
   maps to the right `MessageInternal` with the right payload; a closed
   connection reports its disconnect so its hanging-get state is retired;
   `WatchWindows` answers → parks → wakes on change over a real channel;
   `WatchWorkspaces` reports count/active/occupancy; disconnect drops a
   parked watcher and a later publish is harmless; and **the A11/M4 scenario
   at protocol level** — focus moving A→B wakes A's watcher with `false` and
   B's with `true`.

   *Gotcha worth keeping:* a received two-way `MessageInternal` owns its
   responder, and dropping a responder unreplied closes the connection. A
   test that asserts on a message and lets it drop kills the pump before the
   next request arrives, so these tests hold every received message alive to
   the end. This is the same mechanism the WM relies on to reject a bad
   `WatchFocused` (§3).

   *Why not "in-process against the WM handler":* `CamelliaWm` cannot be
   constructed off-device (it needs Flatland, a `Focuser`, and a
   scene-manager root view). Rather than fake it, the decisions were
   extracted into the pure modules above and the FIDL boundary is tested
   against `Observers` and the pumps directly.

6. **On-FEMU QA — PASSED 2026-07-30.** Run against `camellia_shell_probe`
   (`shell_probe/`), a non-eager session child that stands in for the E2/E3
   shell components that do not exist yet: it holds two `WindowManager`
   connections (windows and workspaces, the panel + dock shape), logs every
   snapshot, and calls `Activate` once on the bottom-most window.

   ```
   ffx component start core/session-manager/session:session/camellia_shell_probe
   ffx log --filter camellia_shell_probe
   ```

   | Check | Result |
   | --- | --- |
   | **A11/M4 acceptance** — launch `cosmic_gallery_app`, type with no mouse | text lands in `text_input`; focusing another window and typing leaves the first untouched. The exact scenario a11_ime_text_manager_spike.md §8.2 recorded as failing. |
   | Snapshot content | `id`/`app_id`/`state`/`workspace`/`focused`/`decorations`/`attention` all populated; `app_id` resolves to `cosmic_gallery_app` / `cosmic_hello_app` |
   | Ordering | bottom-to-top in every snapshot, focused window always last (A7 raise-on-focus, observed through the protocol) |
   | Id stability | ids 1–4 stable across 14 snapshots including raises, state changes, and workspace switches |
   | `Activate` from the stub | raised **and** focused the bottom-most window (`Activate(1)`: order `1,3,4,2` → `3,4,2,1`) — the dock-click verb, over FIDL |
   | `WindowInfo.state` | `Normal` → `Maximized` → `Normal` → `Minimized` → `Normal` tracked live as A6 was driven from the keyboard |
   | `WatchWorkspaces` unpark | `active` 0→1→2→1→0, one line per switch |
   | Focus is workspace-scoped | on an empty active workspace **no** window reports `focused`; switching back restores it |
   | Hanging-get actually parks | 32 s of silence between snapshots while idle; zero output when nothing changes |
   | **Change detection is precise** | switching between two *empty* workspaces woke the workspace watcher but produced **no** `WatchWindows` — the window snapshot genuinely had not changed |
   | Routing drill | `ffx component capability camellia.window`: `WindowManager` is declared and exposed by the WM, with **Offer** rows to `#elements` for `WindowGeometryRegistry` and `WindowSelf` only. No offer ⇒ no element can use it. |
   | Body-click-to-raise (A7's deferred acceptance) | passes with 2–3 windows, via the interim `ActivateSelf` wiring. Re-run against a *non-cooperating* client after G4.2, where it must also pass. |

   One defect was found and fixed during QA: the cosmic apps' own manifests
   were missing `use: camellia.window.WindowSelf`. Session-level `offer` is
   necessary but not sufficient — the element must `use` it too, and the
   symptom is a runtime `No capability available at path /svc/...` warning
   rather than a build error. Both app manifests now declare it.

## 7. Close-out (2026-07-30) — what changed, and what is still owed

§2–§6 above were rewritten to match the code. This section records the
deltas against the pre-build design, so a reviewer can see what the act of
building taught us, and lists the work E0 has not finished.

### 7.1 Where it landed

| Piece | Where |
| --- | --- |
| The protocol (3 protocols, 2 new) | `fidl/camellia.window/window.fidl` |
| Pure snapshot / hanging-get / policy | `camellia_wm/src/{snapshot,hanging_get,self_requests}.rs` |
| FIDL pumps + parked-responder registry | `camellia_wm/src/window_service.rs` |
| Handlers, control verbs, `CreateToplevel` | `camellia_wm/src/wm.rs` |
| Capability declaration / routing | `camellia_wm/meta/camellia_wm.cml`, `session/meta/camellia_session.cml`, and `use` in each cosmic app's manifest |
| QA probe / first `WindowManager` client | `shell_probe/` (`camellia_shell_probe`) |
| Focus source swap + interim click-to-raise | `winit_fuchsia_runtime/src/input.rs` |

The privilege split is real: `camellia_session.cml` offers `#elements`
`WindowSelf` and *not* `WindowManager`, with a comment saying why.

### 7.2 Deltas from the pre-build design

- **`WindowInfo.attention` (field 8) was added.** §5 always said a declined
  `ActivateSelf` "marks attention", but the original table had nowhere to
  put it — which would have made the decline invisible to shells and the
  policy untestable. Additive table field; E3's dock highlight is its first
  consumer.
- **Snapshot ordering was redefined.** The design said "top-128 by z", which
  does not survive contact with windows spread across workspaces. The
  shipped rule is in §2 and in the `.fidl` doc comment. Truncation drops
  from the *front* so the active workspace always survives.
- **The snapshot had to be made deterministic** before `PartialEq` could be
  the change detector — see §3.
- **Window ids needed a registry** — the design assumed the `uint64` id
  existed; `TileId` is an opaque string. See §3.
- **`RequestState` is idempotent, not a toggle.** The layout model's verbs
  *are* toggles (`toggle_maximize`), so the obvious mapping would have
  turned a repeated "please be maximized" into "un-maximize" — a bug that
  only appears when a client retries.
- **§5's "input-latch window of a press on another tile" clause was
  dropped, deliberately.** The WM cannot observe presses inside child views
  at all (that is G4's entire premise), and a press on WM-owned chrome
  already becomes a grab — so the grab check subsumes it. §5's table is now
  exactly what the code does.
- **`WatchFocused` rejection semantics were specified** (close the channel;
  runtime reconnects) — the design had not considered the start-up race.
  See §3.
- **`create_child_tile` was extracted** so `CreateToplevel` and
  `PresentView` share one path. See §3.
- **The test plan moved rather than being faked** — `CamelliaWm` is not
  constructible off-device. See §6.5.

### 7.3 Additions not in the original design

- **`camellia_shell_probe`** (`shell_probe/`) — a permanent, **non-eager**
  session child that exercises the privileged surface (§6.6). It was not in
  the design because the design assumed a throwaway test binary; making it a
  session child is what the privilege split actually requires, since
  `#elements` cannot be offered `WindowManager` by construction. It costs
  nothing when not started, and it is the natural harness for developing E2
  and E3 against a live WM. `camellia_session.cml` offers `WindowManager`
  to it and to nothing else.
- **`use: camellia.window.WindowSelf`** in `cosmic_gallery_app` and
  `cosmic_hello_app` manifests — see §6.6's defect note.

### 7.4 Still open (deliberately, and tracked elsewhere)

- **`CreateToplevel` has no caller.** Its runtime leg is W4/A8, as designed;
  E0 ships the protocol and the WM implementation, so that path is built and
  unit-tested but unexercised on device.
- **`title` and `decorations` are placeholders** until C1 and C6 (§2).
- **The interim `ActivateSelf` click wiring is deleted at G4.2**, not here
  (§1.1, §3).
