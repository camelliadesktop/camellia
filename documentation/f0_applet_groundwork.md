# F0: applet groundwork -- one applet, its own privileges; the bar from settings

Status: **done** (2026-11-24); close-out in §9. Roadmap: [ROADMAP_WM.md](../ROADMAP_WM.md)
Epic F, F0. Lands before F5 (audio), whose control protocols must reach the
audio applet alone. Carries DEBT14 for the runtime crate
(`documentation/tech_debt.md`). Preceded by SEC1
(`sec1_privileged_settings_keys.md`), found while designing this.

## 1. Goals and non-goals

Today (F1, A8 §7, E5):

- the panel hard-codes each applet: a name, a URL and a slot width
  (`CLOCK_APPLET*`, `NOTIFICATIONS_APPLET*` in `camellia_panel/src/main.rs`),
  and a slot in its view for each;
- every applet is created in one collection, `#applets`, and **every member
  of a collection gets every offer to it**: the clock is offered the
  notification store (`camellia.notifications.Notifications`: read and
  dismiss every notification), and the notifications applet is offered the
  clock's preferences (`UserState.clock`);
- the runtime's applet tasks (the view watcher, the pointer injector, the
  hosted-view declaration) are detached: nothing ends them but the view
  closing, and a crashed applet stays gone until the panel restarts.

**Goals**

1. **Each first-party applet is a static child of the panel**, offered
   exactly what it uses. Privilege is a component-graph fact, checked by
   `cmc` at build time; no setting can put a different component into an
   applet's place (SEC1's lesson, one level down).
2. **The bar's applets come from settings**, per account: three ordered
   lists of applet *names* (`start`, `center`, `end`), each name one the
   panel declares. An unknown or repeated name is dropped and logged. Live:
   a change shows or hides applets without a panel restart.
3. **The panel owns each applet's execution**: starts it when shown
   (`fuchsia.component.Controller.Start`), stops it when hidden
   (`ExecutionController.Stop`), and learns when it dies (`OnStop`). A dead
   applet is relaunched with capped exponential backoff, and given up after
   repeated quick failures.
4. **DEBT14 for `winit_fuchsia_runtime`**: no `detach()` left in the crate.
   Every task has an owner: the runtime's own named scope, a window's, or an
   applet's -- so removing an applet ends all its work.

**Non-goals**

- A Settings page to arrange applets (with F5, when there are more than
  two; until then `settings-ctl`).
- Third-party applets (F8: a dynamic collection, offered only drawing
  basics, behind consent). F0 removes `#applets`; F8 adds its own.
- New applets (F5, F4a, F3).

## 2. Architecture and topology

```
camellia_wm
 └─ #shell
     └─ panel (camellia_panel)
         ├─ clock          static child, startup: lazy   uses: draw + Theme + intl + UserState(clock)
         └─ notifications  static child, startup: lazy   uses: draw + Theme + Notifications
             "draw" = sysmem, Flatland, composition.Allocator, tracing,
                      input3.Keyboard, WindowSelf, fonts, icons
```

### 2.1 The panel's catalogue (`camellia_panel/src/applets.rs`, pure)

One table, the only place an applet is named in Rust:

| name | width (logical) | default zone |
|---|---|---|
| `clock` | 240 | center |
| `notifications` | 48 (the bell) | end |

A name here and a static child of that name in `camellia_panel.cml` must
agree; a unit test reads the manifest and holds them to each other (both
ways), as R2 does for `UserState`.

`layout(config) -> Layout { start, center, end }`: the configured lists,
each name kept only if the catalogue has it and it has not appeared
earlier (in any zone), in order. A missing `applets` section is the
catalogue's defaults; an explicitly empty list is empty. Every dropped name
is returned for one log line.

`diff(old, new) -> Changes { start: [...], stop: [...] }`: which applets to
start and stop. A move between zones or a reorder is neither: the slot moves,
the applet keeps running and is re-placed by its slot's new bounds.

### 2.2 Settings

`camellia_settings/data/defaults.ron`:

```ron
panel: (
    opacity: "auto",
    // F0: the applets the panel shows, by name, in order. Names are the
    // panel's own (its static children); anything else is ignored.
    applets: (
        start: [],
        center: ["clock"],
        end: ["notifications"],
    ),
),
```

An account's own value (U6 user layer). **Not a machine key**: it names
applets, never components -- the panel decides what each name runs and
what it may use. The panel reads it through `camellia.settings.Config`
(already offered to `#shell`), in the dock's and launcher's `settings.rs`
shape.

### 2.3 Applet execution (`winit_fuchsia_runtime/src/shell.rs`)

`Request::EmbedApplet { name }` (the URL goes: it is the manifest's):

1. `Realm.OpenController(ChildRef { name, collection: None })`;
2. `Controller.Start(StartChildArgs::default(), execution)`. Already started
   (a previous embed whose stop has not finished) stops it first and waits
   for `OnStop`, so the new start is a fresh process -- the runtime takes
   exactly one `CreateView2` per process;
3. `Controller.OpenExposedDir` -> `ViewProvider.CreateView2`, the viewport
   and transform as today (a child of the root, parked until placed);
4. the applet's tasks spawn into **its own child scope**: the view-status
   watcher, the pointer injector's queue, the hosted-view declaration, and
   the `ExecutionController` event watcher.

`Request::RemoveApplet { name }`: take the applet out of the registry; in
Flatland, detach then release (`RemoveChild` of its transform from the root,
`ReleaseTransform`, `ReleaseViewport` -- detach before release, and never a
`RemoveChild` of a detached transform); withdraw its hosted declaration;
drop its scope (every task ends); `ExecutionController.Stop`.

`ShellEvent::AppletGone { name, reason }`, `reason` one of `ViewClosed`,
`Stopped` (the process exited: `OnStop`), `Failed(String)` (could not start).
The panel's answer is the relaunch policy (§2.4).

### 2.4 Relaunch

The WM's `RelaunchPolicy` (E1 §7.5: 1 s doubling to 30 s, reset by 60 s of
healthy uptime) moves, unchanged, into a small shared crate,
`camellia_relaunch`, used by the WM and the panel. It gains an optional
limit: the panel gives up after **5** consecutive failures without a healthy
run, logs it once, and leaves the slot empty until the layout changes (a
settings write naming it again) or the panel restarts. The WM passes no
limit (its behaviour is unchanged; its tests move with the type).

The policy is the panel's UI-side state (one per slot), and so is the
timer: a delayed iced `Task` that answers with the slot's **generation**.
A layout change or a fresh embed bumps the generation, so a relaunch that
fires for an applet since hidden or already back is ignored -- no
cancellation to get right, and no timer on the runtime's worker.

### 2.5 DEBT14 in the runtime crate

| Site | Owner after |
|---|---|
| `shell::handle`'s 14 request tasks | the runtime scope's `shell` child (a `WatchWorkspaces` loop lives for the process; it is owned, named, and ends with the runtime) |
| `WatchShellVisible { koid }`, `soak::spawn(koid)` | that window's scope |
| applet tasks (view watcher, injector, hosted declaration/withdrawal, execution events) | the applet's scope (§2.3) |
| `run_on_worker` jobs (`RuntimeMessage::Run`) | the runtime scope's `jobs` child |
| `lib.rs`: ViewProvider/document/clipboard servers | the runtime scope |
| `fonts.rs` follow, `theme.rs` feed | the runtime scope's `fonts` / `theme` children |
| `popup.rs` fade-out teardown | the parent window's scope, if it is still alive; else the runtime scope |

The runtime scope is one `fasync::Scope::new_with_name("camellia_runtime")`
owned by `run_runtime` for the worker's life; modules reach it through one
accessor (`scope::runtime()`, a `ScopeHandle` set once on the worker). A
handle used after the scope is gone spawns nothing (fasync's documented
behaviour), which is the right outcome at exit.

**Why this matters beyond the rule**: an applet's injector queue and watcher
outlived a removed applet's view only by luck (the view closing); with
removal and relaunch (§2.3-2.4) they would not, and a stale injector would
send presses to a dead device.

## 3. API and protocol

No FIDL change. Within the runtime crate (`shell.rs`):

- `Request::EmbedApplet { name }` (was `{ name, url }`) and
  `Request::RemoveApplet { name }`;
- `ShellEvent::AppletGone { name, reason: AppletGoneReason }` (was
  `error: Option<String>`).
- `pub const APPLET_COLLECTION` goes.

The panel is the runtime's only applet host; nothing else changes.

## 4. Routing

`camellia_panel.cml`:

- `children`: `clock`, `notifications` (`startup: "lazy"`, URLs as today);
- the `#applets` collection goes;
- offers become per child: the draw set to both; `fuchsia.intl.*` and
  `UserState.clock` (renamed `camellia.accounts.UserState`) to `#clock`
  alone; `camellia.notifications.Notifications` to `#notifications` alone;
- `use`: `camellia.settings.Config` (the layout) -- already offered to
  `#shell`; `fuchsia.component.Realm` from framework, as today.

A manifest test (panel): each child is offered exactly its set; no child is
offered another's; `Session` reaches no child (F7's test, re-aimed).

Storage: `#applets`' `persistent_storage` existed for the clock's `/data`,
which U6 replaced with `UserState`; neither child uses storage.

## 5. Performance

- Hidden applets never start (lazy children, started only when shown): a
  user who hides the clock saves its process.
- Live layout changes re-place slots (a re-measure) and start/stop only
  what changed.
- Scopes add no per-frame cost; spawning into a scope is the same cost as a
  detached task.

## 6. Security threat model

- **Per-applet least privilege**: the clock can no longer read
  notifications, and the notifications applet no longer holds the clock's
  preferences. F5's audio control will reach the audio applet alone.
- **Settings name, never point**: a layout entry is matched against the
  panel's own table; it cannot introduce a URL, change a route, or reach a
  third-party package. A per-account value is therefore safe (SEC1's rule
  is about settings that name components).
- **No new capability** for the panel: `Realm` is a framework capability;
  `Controller` and `ExecutionController` come from it.
- **Crash containment** (epic acceptance): an applet's crash is its own
  process; its tasks in the panel's runtime are in its scope and end with
  it; the relaunch is capped and gives up.

## 7. Tests

**Unit**

- `applets.rs`: defaults when the section is missing; unknown and repeated
  names dropped (and reported); an empty list stays empty; `diff` starts
  and stops only what changed, and a move or reorder is neither.
- The catalogue against the manifest (both directions), and per-child
  offers (§4).
- `camellia_relaunch`: the WM's existing tests, moved; the limit gives up
  after five quick failures and a healthy run resets it.
- Runtime: the applet registry's removal releases in the right order
  (detach, then release) -- the Flatland calls recorded against a fake.

**Scripted (T3)**

- `applets_from_settings`: with the panel up, `settings-ctl` writes a layout
  without the clock -- the clock's slot goes and its component stops
  (`ffx component show`, or its Inspect gone); writing it back brings it,
  ticking; moving the bell to `start` re-places it (a click on it at the
  new place opens its history).
- `applet_relaunch`: kill the clock applet's process; it is back within the
  backoff, its popup opens.
- The existing goldens (`system_menu`, `toast`) unchanged: the default
  layout is today's bar, pixel for pixel.

**FEMU QA (by hand)**: hide/show/move by `settings-ctl`; a crash storm
(kill five times quickly) leaves the slot empty with one log line; logout
and login restore each account's own layout.

## 8. Decisions (operator, 2026-11-24)

1. First-party applets are **static children** with per-child offers; F8's
   third-party applets get a dynamic collection.
2. The layout is **per account**, by name, from the panel's declared set.
3. **Relaunch with backoff**, giving up after repeated quick failures.
4. **Three zones**: start, center, end.
5. **No Settings page yet** (with F5).
6. **DEBT14 for the whole runtime crate** in this change.

## 9. Close-out (2026-11-24)

**As built.** As designed, with these specifics:

- `winit_fuchsia_runtime/src/scope.rs` owns the runtime's tasks: one root
  scope held by `run_runtime`, with named children (`services`, `feeds`,
  `shell`, `windows`, `jobs`, `applets`) detached into it; a window's work
  in its `WindowRuntime` scope; an applet's in a child scope its registry
  entry owns. `retire_applet` is the one teardown for a removal, a re-embed
  and a death: it takes the entry out (only the embedding it was asked
  about), detaches then releases the transform and viewport, withdraws the
  hosted view, stops the component and cancels the scope from the
  runtime's `shell` scope (it may run inside one of the applet's tasks).
  No `detach()` is left in the crate.
- `shell::delay` times the panel's relaunch on the worker's fasync clock,
  so the panel needs no executor timer of its own.
- The panel publishes `root/applets`: the layout, and for every catalogue
  applet `shown`, `ready`, `embeddings_total`, `failures`, `gave_up`.
  Added during testing: Inspect is the only way a scenario can tell a
  running applet from a stopped one, and the first thing to read when one
  is missing.
- `testing/camellia_cml` gained `Manifest::children()` for the catalogue
  test.

**Found in testing.**

1. **The layout never reached the bar** in some panel launches. The
   settings feed's channel was made by `settings::start()`, called from an
   async `init` task; when iced polled the subscription first, `events()`
   found no receiver and returned `Pending` without registering a waker,
   and was never polled again. The logs showed two scenario panels with no
   layout line and a third, later one that won the race. Fixed twice: the
   channel is made on first use by either side, and `start()` runs
   synchronously in `init`, as the dock's and launcher's do (theirs were
   never exposed). The rule: **a stream that returns `Pending` must have
   arranged a wake** -- "nothing yet" is not "nothing ever".
2. **Hiding really stops the component**: `ffx component show` of
   `shell:camellia_panel/clock` reads Running, then Stopped after the
   layout drops it, then Running again (a fresh process) when it returns.

**Known noise.** When the panel itself is torn down, the framework stops
its children first, so the panel logs "applet ... gone ... relaunching in
1000 ms" for each before it exits. Nothing is relaunched (the panel is
gone); left as is rather than add a shutdown path to the panel for a log
line.

**Tests.** Unit: the catalogue, layout parsing (defaults, empty, unknown
and repeated names, a bad document), `diff`, the catalogue against the
manifest's children, per-applet offers (and no `Session` or
`WindowManager` to any applet, no collection); `camellia_relaunch` (the
WM's tests moved, plus the limit and its resets); `camellia_cml`'s
`children`; the accounts tests re-aimed at `#clock`; Settings keeps
`panel.applets` out of its rows. T3: `applets_from_settings` (hide, show,
move, an unknown name), `applet_relaunch` (the clock killed, back within
its backoff); `system_menu` and `toast` unchanged, pixel for pixel.
`run_all.py` green.
