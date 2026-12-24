# H7 — Window manager restart

Status: **done (2026-10-31)**. ROADMAP_WM.md H7. Acceptance (roadmap):
killing `camellia_wm` restores a usable session within seconds; limits
documented. Do before U4, whose logout tears the same graph down on
purpose.

Decision (operator, 2026-10-31): apps that were open when the window
manager died are **relaunched** (not kept alive, not dropped).

## 1. Goals and non-goals

Goals:
- The window manager restarts by itself after a crash, quickly, without
  restarting the session (settings, notifications, fonts, accounts, the
  app host keep running).
- The desktop comes back: the scene, the shell (panel, applets, dock,
  launcher, wallpaper), and the apps that were open, through the app host,
  at their saved geometry.
- A crash loop cannot spin: restarts are rate limited, and an app that
  crashes the window manager is not relaunched into it again and again.
- The teardown of the window manager's subtree always completes (§2.3).

Non-goals: keeping app processes alive across the crash (needs an
`element_manager` patch and per-window view re-creation in the runtime; a
follow-on, §7), restoring each app's workspace (no verb moves a window
between workspaces; relaunched apps open on the active workspace),
restoring app content (U6 per-user state; apps that save lose little).

## 2. Facts (FEMU, 2026-10-31)

### 2.1 What a restarted window manager already does

`ffx component start` on a killed window manager brings back the whole
desktop with **no code change**: `CamelliaWm::new` calls
`fuchsia.session.scene.Manager.PresentRootView` again, which replaces the
root view, and bring-up relaunches every shell surface (each is destroyed
before it is created, E1). Measured: 216 ms from the start request to a
running window manager, and the full shell listed within seconds.

### 2.2 What happens to everything else

- **Nothing restarts it.** The session has no program, and session_manager
  restarts a session only on request (`fuchsia.session.Restarter`). A
  window manager that dies leaves a white screen until the session is
  restarted by hand.
- **Every app dies.** `element_manager` treats the presenter's
  `ViewController` closing as "the presenter dismissed this element" and
  drops it, which kills the component (`run_element_until_closed`). A
  window manager crash closes every `ViewController` at once.
- The shell surfaces (`#shell`, `#privileged` are the window manager's own
  transient collections) are destroyed by the component framework as part
  of its stop (`destroy_dynamic_children`).

### 2.3 The teardown deadlock (fixed here)

Before this task, stopping the window manager **hung forever** once the
panel's clock applet had been up a while: `ffx component stop` and a
restart never returned, `shell:camellia_panel` stayed listed, and the
framework never recorded the window manager as stopped. Bisected on device
(each surface destroyed alone: fine; the window manager stopped with no
applets: fine; with only the notifications applet: fine; with the clock:
hangs; the clock's storage and intl routes removed: still hangs), then
read from the code:

1. The window manager stops; the framework destroys its collection
   children before it counts as stopped.
2. The clock applet's view (hosted by the panel, A8) closes, and the
   panel's runtime **withdraws the hosted view by opening a new
   connection** to `camellia.window.WindowManager`
   (`shell.rs::withdraw_hosted`).
3. That open routes to the stopping window manager, so the framework
   queues an on-demand **start** of it behind the stop. The open is a task
   in the panel's execution scope.
4. The panel's destroy waits for its execution scope; the window manager's
   stop waits for the panel's destroy. Deadlock.

Only the clock registers a hosted view, and only once its view is up,
hence the clock and the time dependence. **Rule: a component below the
window manager must never open a new connection to a protocol the window
manager serves once it has gone.** The runtime now has one door for those
connections (`winit_fuchsia_runtime/src/wm_link.rs`): the first sign of
the window manager going (a long-lived watch ended, a call on an open
channel failed) closes it for the process, and the hosted-surface calls
share one connection that withdrawal never re-opens. Every runtime
connection to `WindowManager`, `WindowSelf` and `WindowGeometryRegistry`
goes through it.

Found on the way: the clock applet's and the font server's `data` storage
uses were **optional**, which the session never serves (S1 §8): the
clock's format preference has never persisted, and its open hung for the
life of the component. Both are required now.

## 3. Design

### 3.1 `camellia_supervisor`

A new static, eager session child, small and with no UI:

```
camellia_session
├── camellia_wm            exposes fuchsia.component.Binder (framework)
└── camellia_supervisor    uses  fuchsia.component.Binder from #camellia_wm
                                 camellia.window.WindowManager (WatchWindows)
                                 camellia.apps.Launcher (relaunch)
```

- **Watch**: a `Binder` connection starts the window manager if it is not
  running; the framework scopes it to the window manager's runtime, so the
  channel closes when it stops for any reason.
- **Remember**: a `WatchWindows` hanging get keeps the last snapshot of
  open windows (app id, workspace) while the window manager runs.
- **Restart**: when the `Binder` channel closes, connect again after the
  policy's delay (§3.2). A connection made while the stop is still in
  progress simply queues the start behind it.
- **Relaunch**: once the new window manager answers its first
  `WatchWindows`, `Launcher.Launch(app_id)` for each distinct app id of
  the last snapshot, in snapshot order. Ids the library does not know
  (`ffx session add` without `--name`) are logged and skipped.
- **Stop order**: the supervisor depends on the window manager (it uses its
  `Binder`), so the framework stops it first at session shutdown; it never
  sees a session shutdown as a crash.

Why a component and not the app host: restarting the window manager is a
session-level concern with its own failure policy; the app host's job is
launching. Why not session_manager's `Restarter`: it restarts the whole
session, logging out the accounts daemon (U2) and dropping notification
state, which H7 exists to avoid.

`WindowManager` is privileged (shell only); the supervisor is the one
non-shell holder, and uses only `WatchWindows`.

### 3.2 Policy (pure logic, unit-tested)

- Restart at once after a crash. If **3 crashes fall within 60 s**, wait
  1 s before the next restart, doubling per further crash up to 30 s; a
  quiet minute resets it. The window manager is never abandoned: there is
  no desktop without it.
- Relaunch apps only if the previous restart was **more than 60 s ago**. A
  second crash inside a minute restarts the desktop without apps (safe
  mode), so an app that crashes the window manager cannot loop it.
- Inspect: `restarts`, `last_restart_monotonic_ns`, `last_relaunched`
  (count), `safe_mode` (bool).

### 3.3 Runtime (done, §2.3)

`wm_link.rs`; `shell.rs` hosted-surface connection; every `WindowManager`
/ `WindowSelf` / `WindowGeometryRegistry` connection through `connect`.

## 4. Performance

Idle cost: one parked `WatchWindows` and one open `Binder` channel. The
snapshot is a few dozen bytes per window. Restart latency is the window
manager's own bring-up (§2.1) plus the app host's launches.

## 5. Security

The supervisor gets `Binder` on the window manager (start it; nothing
else), `WindowManager` (read the window list; the verbs it could call are
not used, and it is a static system component, not an app), and
`Launcher`. `#elements` gets nothing new.

## 6. Tests

- Unit (`camellia_supervisor`): the restart delay table, the crash window
  reset, the relaunch-or-safe-mode decision, snapshot to launch list
  (distinct, ordered, empty ids skipped).
- Unit (`winit_fuchsia_runtime`): the `wm_link` latch (only a closed
  channel closes it; once closed, `connect` refuses).
- Hermetic (`camellia_supervisor_tests`): a fake window manager that exits
  on its first run after serving a window list, and a recording fake
  launcher: the supervisor restarts the fake (it runs twice) and launches
  the listed app ids once; two quick crashes give safe mode (no second
  relaunch).
- Device (golden scenario `wm_restart`): open Hello, kill the window
  manager, wait: the panel and dock are back, Hello is running again, one
  window.

## 7. Limits and follow-ons

- App processes do not survive; unsaved work is lost (H7b: keep elements
  alive across a presenter restart, needs `element_manager` and runtime
  work).
- Relaunched apps open on the active workspace.
- The Settings app (`#privileged`) is not relaunched; it is not an app-host
  launch.

## 8. Results (2026-10-31, FEMU)

- **Device, by hand**: Hello open (named by its app id, as the launcher
  names it), panel, applets, dock, launcher and wallpaper up; `killall
  camellia_wm.cm`. About 2 s later the window manager, its whole shell and
  Hello are back, Hello focused (screenshot). Supervisor log: "the window
  manager stopped; restarting in 0ns and relaunching 1 app(s)", then
  "relaunched org.camelliadesktop.CosmicHello". A manual restart of a
  killed window manager takes 216 ms to start.
- **Before the fix**: the same kill a minute after boot left a white screen
  and a stop that never completed (§2.3), reproduced on four fresh
  emulators; with the runtime change the teardown completed in all three
  runs since (manual restart, supervisor, golden).
- `camellia_supervisor_unittests`: 4 cases (lone crash, safe mode, backoff
  table and reset, launch order).
- `camellia_supervisor_tests` (hermetic): a crash restarts the fake window
  manager and relaunches B then A, each once; a quick second crash restarts
  it without relaunching.
- `winit_fuchsia_runtime_tests`: 166/166 with the `wm_link` latch case.
- Golden `wm_restart` (new `crash` harness step): 7 steps pass, with the
  panel and clock applet present.
- `run_all.py`: GREEN: build check, 39/39 unit and e2e packages, 36 golden
  scenarios (`wm_restart` among them; the scenarios after it pass on the
  restarted window manager).

Findings:
- **The framework's stop waits for the stopping component's subtree, and a
  descendant's open of a protocol served by the stopping component queues a
  start behind the stop.** Any component that owns a collection must not
  have its children call back into it during teardown. Recorded as a design
  rule in CLAUDE.md.
- **The clock's preferences never persisted** (optional storage, never
  served). They do now.
- `ffx component list` shows a component stuck in `Shutdown` as
  "Unresolved"; component manager's Inspect lifecycle events (`ffx inspect
  show "<component_manager>"`) show which component never reached `stopped`.

## 9. A launch while the session ends (fixed 2026-12-22)

`ffx session restart` hung once, for good: the old session never finished
stopping. The log:

1. The accounts daemon stops first (its offers to the system layer are weak,
   so nothing orders it after the window manager).
2. The settings service sees no account and falls back to the machine's
   layer. There the dock was on, so the window manager launched it, 9 ms
   later. Surfaces the framework was already stopping also looked crashed,
   and were due a relaunch.
3. The framework had fixed the order in which to stop the window manager's
   children; the new dock was not in it. The window manager stopped, then the
   dock made its first connection to it: §2.3's deadlock. `wm_link` cannot
   help, as the dock had never seen a window manager go.

Only the last step needs bad timing: 17 of 17 restarts made the launch, and
one restart in all of them and the day's test runs hung.

**Now the window manager launches nothing for 10 s after the daemon goes**
(`layout::shell::launch_hold`, asked by both launch paths, shell surfaces and
privileged applications). By then an ending session has ended; if the daemon
only crashed, the surfaces held back are launched after the delay. On the same
restarts: 0 launches in 10 teardowns, 22 held.

**Left, and accepted (operator decision)**: a window manager that dies, or is
stopped by hand, within some 40 ms of launching a surface.

| Moment | What happens |
|---|---|
| The surface has connected | `wm_link` latches: it opens nothing more, and the restart works |
| The session is ending | nothing is launched for 10 s, so there is no such surface |
| The surface has not connected yet | it has seen no window manager go, so it connects: §2.3's deadlock, until a reboot |

The last is most likely while the desktop starts, when every surface is
launched at once. The wait is in the component framework, so there is no small
fix in Camellia.

Tests: `nothing_is_launched_for_a_while_after_the_accounts_daemon_goes`; the
`session_restart` scenario, which also reads the log for a launch in the
teardown.
