# camellia_supervisor

Restarts the window manager when it dies, and relaunches the apps that were
open. A static child of the session with no view.

## How it works

- **Watching.** It holds a `fuchsia.component.Binder` connection to
  `camellia_wm`. That starts the window manager if it is not running, and
  the component framework closes it when the window manager stops, for any
  reason.
- **Remembering.** Meanwhile it keeps the window manager's latest
  `WindowManager.WatchWindows` answer: which apps are open, topmost first.
- **Restarting.** When the `Binder` closes, it connects again after the
  policy's delay, which restarts the window manager.
- **Relaunching.** It relaunches the remembered apps through the app host
  (`camellia.apps.Launcher`), each app once, bottom-most first, so the app
  that was on top ends up focused.

## Policy (`policy.rs`, pure)

- **Delay.** The first two crashes within a minute restart at once. From the
  third, the delay starts at 1 s and doubles to at most 30 s.
- **Safe mode.** Apps are relaunched only if the previous crash was more
  than a minute earlier. Otherwise the window manager comes back alone, since
  an app may be what crashed it.

## Tests

- `fx test camellia_supervisor_unittests`: the policy.
- `fx test camellia_supervisor_tests`: hermetic tests of the real supervisor
  with a window manager that crashes and a launcher that records.
- The golden scenario `wm_restart`, on the device.

## Design

[documentation/h7_wm_restart.md](../documentation/h7_wm_restart.md). Read
its §2.3 before changing how anything reconnects to the window manager:
opening a window-manager protocol while the window manager is stopping can
deadlock its restart.
