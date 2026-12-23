# camellia_monitor_app

The System Monitor (M1): CPU, memory, disk, network and graphics, the
session's apps with Quit and Force Quit, and the component tree. Design and
status: [documentation/m1_system_monitor.md](../documentation/m1_system_monitor.md).

A privileged application: the window manager launches it into its
`#monitor` collection (`WindowManager.OpenMonitor`, the `monitor` chord,
`Mod+Shift+Escape`; `wm-ctl monitor`). `#monitor` alone is offered
`camellia.apps.AppControl` and the platform's task and memory statistics;
`src/routing.rs` holds that chain, core to this manifest, by test.

Three pages: Resources (CPU, memory, disk, network; the first shown), Apps
(memory, CPU, sysmem's graphics buffers, presents per second; Quit and
Force Quit) and Processes (the component tree). It samples only while its
window is shown: Resources' figures on every page, so its charts keep
recording, and each other page's own sources only while it is shown. The
numbers come from the model crate, `camellia_monitor`. FIDL stays on the
runtime's worker; the job walks and the snapshot's decoding run on the
sampler's own thread, so they never hold up the window's frames or input.
A source that fails after answering is retried with backoff; one that never
answered is reported as not given to this build. Like every privileged
window, it closes when the logged-in account changes.

Its own Inspect: `root/monitor` (samples, the snapshot's wall time and
memory_monitor2's CPU for it, the interval, the job walk, the accessor
read) and `root/ui` (`apps_listed`, `last_action`, which the T3 scenario
`monitor_force_quit` waits on).

| File | |
|---|---|
| `meta/camellia_monitor_app.cml` | the app's uses |
| `meta/camellia_monitor.core_shard.cml` | the platform route to session-manager (injected by `//local/BUILD.gn`) |
| `src/main.rs` | the app: navigation, messages, Quit and Force Quit |
| `src/pages.rs` | the three pages |
| `src/sampler.rs` | the sources (FIDL on the runtime's worker, synchronous work on its own thread); the schedule; retries; the snapshot budget |
| `src/rows.rs` | the Apps and Processes rows, groups, search and sort |
| `src/graph.rs` | the graph and meter widgets |
| `src/format.rs` | bytes, rates, percentages |
| `src/routing.rs` | the routing test |
