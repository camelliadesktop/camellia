# M1: System Monitor

Status: **done** (2026-12-18 to 2026-12-19; close-out in §11). The M0
spike's findings (§10) are folded into §4-§6; §10.1-§10.9 record each
step and the reviews. Roadmap: Epic M (system monitor). M1 is the app,
`AppControl`, the chord, the applet and the storage pieces.

## 1. Goals and non-goals

**Goals.**

- A **System Monitor** application, native in two senses: Fuchsia's own
  units and sources (components, jobs, memory_monitor2's attribution,
  memory pressure), and Camellia's own patterns (a privileged app in its
  own collection, privilege by routing, the app host as the one lifecycle
  path).
- **Apps** page: the Camellia applications running in the session, each
  with CPU, memory, graphics memory, frame rate and renderer, and **Quit** /
  **Force Quit**.
- **Processes** page: the component tree (System, Session, Your apps),
  each component expandable to its Zircon processes, with CPU and memory.
- **Resources** page: CPU (total and per core), memory (used, breakdown,
  pressure), disk, network.
- A **WM chord** (`Mod+Shift+Escape`, editable) that opens the monitor even
  when the focused app is frozen.
- A **panel applet**: CPU / memory sparkline and the memory pressure level;
  a popup with the numbers and **Open System Monitor**.
- **Storage**: the disk's free space and a breakdown (apps and system,
  system data, you, other accounts) and disk activity in the monitor;
  **each app's size** (its package, the part shared with other apps, and
  this account's data and documents) in **Settings > Apps**, next to
  Uninstall; a **low-space notification** from the store.

**Decisions (operator, 2026-12-18).**

- Force Quit acts on **Camellia apps only** (the user layer's `#elements`,
  `#files_app`, `#applets`), by app id through the app host. System
  components and processes are visible and read-only. Nothing holds kill
  authority over the system.
- Processes are a **component tree**, Fuchsia's unit. No flat `top` list.
- **G4c (hang detection) is not in M1**; M1 leaves it a seam (§5.3).
- **Lean shape**: no daemon and no new FIDL library. The monitor app holds
  the read-only platform capabilities itself, in its own collection. New
  FIDL is `camellia.apps.AppControl` and `WindowManager.OpenMonitor` only.
- v1 extras: the chord, the applet, **memory pressure**, **per-app frame
  rate**, **per-app graphics memory**, **memory breakdown**.
- Storage: app sizes live in **Settings > Apps** (where the user acts on
  them), not in the monitor; the monitor's Disk card shows the drive. The
  **store** warns when the disk is nearly full, on its existing timers.
  **Per-account quotas are a later task** (Epic U's "quotas" follow-on).

**Non-goals.** Killing or restarting system components or shell surfaces;
per-process kill; GPU utilisation (no platform API, §4.5); per-app network
or disk use (Fuchsia does not account them per component); threads,
handles, VMAPs, stack traces (`ffx process`, `ffx profile memory`); history
beyond 60 s or across app restarts; admin-only views; per-account quotas
(`fuchsia.fs.startup.Volume.SetLimit`, their own task); a "Clear data"
action; a "Manage storage" button on the low-space notification (§5.7).

## 2. Where it lives

```
camellia_session
├── camellia_app_host    + camellia.apps.AppControl (Quit / ForceQuit)
├── camellia_wm          + WindowManager.OpenMonitor, the `monitor` chord
│   ├── #monitor         NEW privileged collection: camellia_monitor_app
│   └── #shell → panel → monitor applet (NEW static panel child)
└── user:session         the apps Quit / Force Quit act on

core (platform, unchanged)
├── memory_monitor2      per-component memory: the source of truth
└── archivist            Inspect: per-app frame counters, netstack counters
```

- **`camellia_monitor_app`** (base, libcosmic, `cpu+gpu`, app id
  `org.camelliadesktop.SystemMonitor`): a privileged application like
  Settings, the Store and About. The WM launches it by a fixed verb
  (`OpenMonitor`) into `#monitor`, which is offered exactly what it uses
  (§6). An offer to a collection reaches every member, so it shares none.
  All platform reads run on the runtime's worker thread (`run_on_worker`),
  never on the iced thread.
- **`camellia_monitor_applet`** (base, a static panel child like the clock,
  F0): `fuchsia.kernel.Stats` and `fuchsia.memorypressure.Provider` only.
- **The app host** gains `AppControl`. It already owns the user layer's
  lifecycle (`stop_app`, P3b); quitting is its verb.
- **The WM** gains `OpenMonitor` and the `monitor` chord action.
- **Storage** (§5.6, §5.7): the store sizes packages and warns on low
  space; the files service totals an app's folders; Settings > Apps shows
  both. Three verbs on existing protocols, no new route.

### 2.1 Why no daemon

memory_monitor2 already does the per-component work (attribution, shared
memory, sysmem). What remains is a few reads and arithmetic, needed only
while the monitor is on screen. A daemon would add a component, a FIDL
library and a second copy of every number, to keep a read-only job-tree
view out of a GUI process. That view cannot kill or read memory (§6), and
its data is the kernel's, not hostile input. If a second consumer of
per-component CPU ever appears, that is the trigger to extract a service.

## 3. Protocols

### 3.1 `camellia.window.WindowManager.OpenMonitor`

The same shape as `OpenSettings` / `OpenStore` / `OpenAbout`
(`-> () error OpenSettingsError`), one verb per privileged app. The chord
and the panel's applet popup both use it (the request path calls the UI
path's function).

### 3.2 `camellia.apps.AppControl` (new protocol, existing library)

```fidl
/// M1: quit and force-quit an application by app id. Served by the app
/// host; routed to the System Monitor app alone.
@discoverable
open protocol AppControl {
    /// As the title bar's close, for every window of the app
    /// (AppActivator.CloseApp): the app may ask to save; replies once each
    /// window closed, was closed at its deadline, or declined.
    flexible Quit(struct { app_id string:255; })
        -> (struct { declined bool; }) error AppControlError;

    /// Ends the app now: its element removed through element_manager, its
    /// component destroyed (P3b's stop_app), its applet too. Nothing is
    /// asked; unsaved work is lost.
    flexible ForceQuit(struct { app_id string:255; })
        -> () error AppControlError;
};

type AppControlError = flexible enum {
    NOT_LOGGED_IN = 1;
    NOT_RUNNING = 2;
    FAILED = 3;
};
```

No platform method is invented here: every platform call in §4 is checked
against its `.fidl` in the F33 tree.

## 4. Data sources (verified in the F33 tree and on FEMU)

| What | Source | Reaches the session? |
|---|---|---|
| CPU per core, total | `fuchsia.kernel.Stats.GetCpuStats` (`idle_time` per core; deltas) | yes (`session_manager.cml:137`) |
| Memory, system + breakdown | `fuchsia.memory.attribution.plugin.MemoryMonitor.GetSystemStatistics` | **no**: memory_monitor2's core shard exposes it to `core` only; blessed patch (§6) |
| Memory per component | `MemoryMonitor.GetAbridgedSnapshot` (principals, their jobs and processes, VMOs; Starnix omitted) | as above |
| Graphics memory per app | sysmem's Inspect, `bootstrap/sysmem` `root/sysmem/collections/*`: `size_bytes` x `vmo_count`, charged to the app whose process is a client (`collection-at-allocation-*/debug_id`, the process koid), via ArchiveAccessor (§10.5; step 4's runtime `buffer_bytes` was an estimate and is no longer read) | yes (§10, M0.2: attribution charges sysmem pages to sysmem's pool, not to the app) |
| Memory pressure | `fuchsia.memorypressure.Provider.RegisterWatcher` / `Watcher.OnLevelChanged` | yes (`camellia_session.cml:862`) |
| CPU per component and process | `ZX_INFO_TASK_RUNTIME` on the jobs and processes the snapshot names, reached through `fuchsia.kernel.RootJobForInspect` | **no**: blessed patch (§6) |
| Frame rate per app | each app runtime's Inspect `windows/<koid>/present_pipeline/presents_total` (`winit_fuchsia_runtime/src/metrics.rs`), renderer `render/backend` (`gpu.rs`), via `fuchsia.diagnostics.ArchiveAccessor` | yes; the accessor is system-wide (§10, M0.4) |
| Disk: total, used, per volume, activity | Fxfs's Inspect, `bootstrap/fshost/fxfs`: `fs.usage`, `fs.volumes/<name>/used_bytes`, `stores/*/device_{read,write}_ops`, via ArchiveAccessor | yes (seen on FEMU, §4.4) |
| App package size | the pinned package directory the store already resolves (`meta/contents`, `fuchsia.io` `GetAttributes`: `content_size`, `storage_size`) | yes: the store's own resolver |
| App data size | the files service walks `apps/<id>` and `files/AppData/<id>` on the account's volume | yes: inside the user layer |
| Network | each interface's name and rx/tx bytes from netstack's Inspect via the same ArchiveAccessor (`fuchsia.net.interfaces.State` was routed for an online indicator and never used; removed in §10.7) | yes; counters checked in M0 |

### 4.1 Memory: memory_monitor2

memory_monitor2 (`//src/performance/memory/attribution/monitor`) is the
platform's component-based memory accounting. Component runners (the ELF
runner, driver_manager, Starnix) serve `fuchsia.memory.attribution.Provider`
and report each component they run as a **principal** with its jobs and
processes; memory_monitor2 names them through
`fuchsia.component.Introspector`, walks the job tree read-only and
attributes every VMO, sysmem buffers included, giving each principal
**Private**, **Scaled** (shared memory divided among its sharers) and
**Total**. `ffx profile memory components` is its client.

- It is already this product's memory monitor: `products/workbench/
  BUILD.bazel` sets `memory_monitor_versions: ["v2"]`, and
  `core/memory_monitor2` runs on FEMU. Assembly allows V2 in every build
  type (`memory_monitor.rs`; only `V1WithProfiling` refuses user builds).
- The API is `@available(added=HEAD)` and marked under construction
  (fxbug 307580082). Camellia builds in-tree, so it can use it; a Fuchsia
  release move may need small fixes (recorded in the upgrade recipe).
- The UI shows **Scaled** as "Memory" (the fair share; the columns sum to
  the total) and Private / Total in the detail view and tooltips.
- **Graphics memory** per app does **not** come from attribution (M0.2):
  an app's sysmem buffers (`WinitFuchsiaSurface:*`) appear in its
  principal with 0 committed bytes, because their pages belong to sysmem's
  pool VMO, which memory_monitor2 charges to the display / sysmem driver
  (on FEMU, `SysmemContiguousPool` under goldfish-display). The app's
  runtime knows exactly what it allocated, and already publishes it per
  window (`buffer_pool/pool_size`, `envelope/envelope_width` /
  `envelope_height`); M1 adds one `buffer_bytes` property per window (the
  sysmem-negotiated size, stride included), and `wgpu_fuchsia` the same
  for its swapchain. The monitor sums them per app. The system-wide
  graphics total stays memory_monitor2's "Graphics" bucket.
- **Breakdown** (Resources > Memory): free, kernel (wired, heap, MMU, IPC,
  slab), VMO, compressed, reclaimable, from `GetSystemStatistics`.

### 4.2 CPU

- **System**: per-core `idle_time` deltas from `GetCpuStats`; busy =
  1 - idle / wall.
- **Per component**: `ZX_INFO_TASK_RUNTIME` on the component's **job and
  its descendant jobs**, summed. The kernel aggregates a job over its own
  processes, live and exited (`JobDispatcher::GetTaskRuntimeStats`,
  `exited_process_runtime_stats_`), but **not over its child jobs**
  (M0.3); the snapshot lists each job's `child_jobs`. When a child job
  dies its time leaves the sum, so a negative delta is clamped to 0, never
  shown. Per process the same call on the process. Divided by wall time x cores, so 100% is the
  machine. Job and process koids come from the last memory snapshot, so the
  monitor does not scrape component_manager's Inspect (which samples once a
  minute, too coarse to be live).
- A job not in the last snapshot (a component started since) is reached at
  the next snapshot, at most 5 s later.
- Cost: FEMU has 137 jobs and 136 processes (`ps -T`); a few hundred
  read-only syscalls per sample. M0 bounded a full walk that also reads
  every process's memory (`ps`) below ssh's noise (< ~0.1 s including
  starting `ps`); the exact figure is the monitor's own `walk_us`
  histogram in M1, against the 1 ms budget.

### 4.3 Frame rate

Each Camellia app's runtime already counts presents **per window**
(seen on FEMU in `CosmicHello`: `root/windows/<koid>/present_pipeline/
presents_total`). The monitor reads them for APP components with one
selector-scoped ArchiveAccessor snapshot per interval
(`<moniker>:root/windows/*/present_pipeline:presents_total`,
`<moniker>:root/windows/*/buffer_pool:*`, `.../envelope:*` and
`<moniker>:root/render:backend`, every APP moniker in one request), sums
the windows and shows the delta per second. Idle is 0, which is correct (the runtime presents
nothing when idle). Chromium's pages are drawn by WebEngine and are not
counted; the browser's row shows its toolbar's rate. FEMU caps frame
signals at about 11 Hz.

### 4.4 Disk and network

- Disk: Fxfs publishes its own usage in Inspect. On FEMU
  (`ffx inspect show bootstrap/fshost/fxfs`, 2026-12-18):

  ```
  fs.usage:   total_bytes = 10737418240   used_bytes = 693539600
  fs.volumes: blob                            used_bytes = 687927296
              data                            used_bytes =   2064384
              camellia-user-b3052016...       used_bytes =    204800
  stores/*:   device_read_ops, device_write_ops
  ```

  One selector-scoped read gives the Disk card:
  - **Free of total** (`fs.usage`).
  - **Breakdown**: Apps & system (`blob`: every package, deduplicated),
    System data (`data`), **You** (the logged-in account's volume,
    `camellia_accounts::volume::volume_name`; the name function moves to a
    shared crate rather than being copied), **Other accounts** (the other
    `camellia-user-*` volumes, summed, never listed by name).
  - **Activity**: read and write operations per second from the store
    counters (operations, not bytes; a graph of activity, labelled so).

  All accounts' volumes share one Fxfs, so the space available to the
  logged-in user is the disk's free space. With a per-volume limit
  (`fuchsia.fs.startup.Volume.SetLimit`, held by the accounts daemon)
  Fxfs's `QueryFilesystem` on a volume reports that volume's used and limit
  instead (`FxVolume::filesystem_info_for_volume`): that is the quota task,
  not M1.
- Network: interfaces and online state from the F4 watcher; a throughput
  graph per interface from netstack3's per-device counters (M0.4,
  confirmed on FEMU): `core/network/netstack:root/Devices/*:Name`,
  `root/Devices/*/Counters/Rx:TotalBytes`,
  `root/Devices/*/Counters/Tx:SentBytes` (FEMU's `ethp0004`: 253 MB in,
  3.7 GB out since boot). Loopback (`lo`) is hidden.

### 4.5 GPU utilisation

Not available: Magma offers performance counters to driver-aware clients
only, FEMU's GPU is gfxstream, and the NUC has no Vulkan driver until W6.
What the monitor shows instead is real: per-app graphics memory (§4.1),
frame rate (§4.3) and renderer (CPU or GPU).

### 4.6 Why not process_explorer

`fuchsia.process.explorer.Query` returns names, koids and handle tables
only (no CPU, no memory); its `ProcessExplorer.KillTask` runs on the full
`fuchsia.kernel.RootJob`; it is an eng developer component. M1 needs none
of it.

## 5. The pieces

### 5.1 Sampling (in the app)

| Data | Interval | Only while |
|---|---|---|
| `GetCpuStats`, `GetSystemStatistics` | 1 s | the window shown, any page (§10.5) |
| `GetAbridgedSnapshot` | 5 s (10 s over budget, §7) | Apps or Processes page visible |
| `ZX_INFO_TASK_RUNTIME` walk | 2 s | Apps or Processes page visible |
| ArchiveAccessor: fxfs, netstack | 2 s | the window shown, any page |
| ArchiveAccessor: presents, renderer, sysmem | 2 s | Apps page visible |
| memory pressure | push | always (one watcher, no polling) |

Nothing is sampled while the window is minimized, parked or on another
workspace (the runtime's park signal), so an open but hidden monitor costs
nothing. Buffers (koid tables, ring buffers for 60 s of graphs) are
allocated once and reused: no allocation per sample once warm. Inspect:
`root/monitor/{samples_total, snapshot_ms (histogram), walk_us
(histogram), accessor_ms (histogram)}`.

### 5.2 Pages

- **Apps**: one row per running app (icon, name, CPU, memory, graphics
  memory, frames/s, renderer): APP principals (§5.4) joined with the
  library (`camellia.settings.Library`) for names and icons. Actions:
  **Quit**, **Force Quit** (a confirmation naming the app and saying
  unsaved work is lost). A declined Quit says so and offers Force Quit.
  The monitor is not given `WindowManager`: it does not need the window
  list, and that protocol controls every window.
- **Processes**: System / Session / Your apps, each component expandable to
  its processes; sortable by CPU or memory; a search field. Read-only; APP
  rows have a "Quit app" shortcut to the Apps action.
- **Resources**: CPU (total graph, per-core bars), Memory (used graph,
  breakdown, pressure level with its history), Disk (free of total, the
  §4.4 breakdown, activity graph), Network (per interface; graph if
  counters).

Graphs are canvas widgets redrawn once per sample; damage tracking (B17)
keeps redraws to the cards that changed.

### 5.3 Quit and Force Quit

- **Quit** = `AppControl.Quit` → app host → `AppActivator.CloseApp` (the
  WM's close arbitration: `WatchCloseRequested`, 5 s deadline, A8).
- **Force Quit** = `AppControl.ForceQuit` → `stop_app` without the close
  step: `RemoveElement`, then `destroy_child` if anything is left, then the
  app's applet. The WM sees the views go (B27 / H7 paths). The supervisor
  relaunches apps only after a WM restart, so it does not resurrect them.
- **G4c seam**: when G4c lands, the WM's per-window "not responding" state
  joins the Apps row; nothing in M1 changes shape for it.

### 5.4 Classification

A principal's moniker under `core/session-manager/session:session/
user:session/` in `#elements`, `#files_app` or `#applets` is **APP** (its
app id is the child name, P1a); anything else under `session:session` is
**Session**; the rest is **System**. One pure function, unit-tested
against monikers taken from the FEMU report.

### 5.5 The chord and the applet

- **Chord**: WM action `monitor`, bound to `Mod+Shift+Escape` in
  `defaults.ron` (`Mod+Escape` is `lock`; shifted is the task-manager
  convention). In the hotkey table, so it works when the focused app is
  frozen; refused under the curtain like every chord. Settings > Keyboard
  lists it (a string action, G4b's rule).
- **Applet** `monitor` (catalogue entry in `camellia_panel/src/applets.rs`;
  off in the packaged layout, turned on in Settings > Dock & Panel, F9):
  a two-line sparkline (CPU, memory) at 1 s while the panel is shown, the
  pressure level as a colour when not normal, and a popup with the last
  minute's graphs, the numbers and the shortcut that opens the System
  Monitor. **No button** (operator, step 6, §10.6): an applet holds nothing
  that opens a privileged window.

### 5.6 App sizes in Settings > Apps

Each app's page in Settings > Apps shows, next to Uninstall:

- **App**: the package's own size; **Shared**: the part of it in files
  other packages also use (stored once by the system, so not freed by
  uninstalling this app alone); for an image app, "Part of the system".
- **Data**: this account's hidden folder (`apps/<id>`); **Documents**:
  its visible folder (`files/AppData/<id>`).

Where the numbers come from:

- **Package** (the store). For each pinned package the store already opens
  (`packaged.rs`), it reads `meta/contents` (path = content hash), totals
  each blob's `content_size`, counting a blob once, and marks as shared the
  blobs another pinned package also lists. This is the **uncompressed**
  size (M0.6: a package file's `storage_size` equals its content size,
  e.g. `libvfs_rust.so` 7.5 MB either way; the compressed size Fxfs stores
  is not exposed per blob), so the label is "App size" with a tooltip
  ("uses less on disk: the system stores apps compressed"). The disk's
  true total for every package is the `blob` volume (§4.4). Cached per package hash in memory, so
  it is computed once per install, update or boot (§10.8: read lazily, at
  the first `Apps.List` that wants it, not at boot). Two new `AppInfo`
  fields: `8: package_bytes uint64; 9: shared_bytes uint64;` (a table, so
  older readers are unaffected).
- **Data and documents** (the files service, on request only). A new
  `camellia.files.AppStorage.Usage(app_id) -> (struct { data_bytes uint64;
  documents_bytes uint64; })`, beside `Remove` (one walk of the two folders
  summing each file's content bytes -- `metadata.len()`, equal to its
  storage size for package files (M0.6) -- off the request thread with
  `unblock` like `Remove`, bounded by an entry count and a deadline). It reaches Settings by the path
  uninstall already uses: Settings → `camellia.apps.Apps.GetStorage(app_id)`
  (store) → `camellia.apps.AppRemover.StorageUsage(account, app_id)` (app
  host; the same account check as `RemoveApp`) → `AppStorage.Usage`. No new
  route: each hop is a protocol its caller already has. Asked only when an
  app's page is opened, never on a timer.

The monitor's Disk card says "App sizes: Settings > Apps" as text, not a
button: opening Settings is `WindowManager.OpenSettings`, and the monitor
is deliberately not given `WindowManager` (§5.2). The same one fix as the
notification's (§5.7) would serve it.

### 5.7 Low-space notification (the store)

The store already runs timers (P6) and posts notifications (P0b). It
checks free space with `QueryFilesystem` on the **logged-in account's
volume**, through the directory it already holds there (`UserState.store`,
U6), and on its own `/data` when nobody is logged in. Fxfs answers a volume
with no limit with the whole filesystem's totals, and a limited volume with
its own used / limit (`FxVolume::filesystem_info_for_volume`), so this one
call is right today (the disk) and after quotas (the account's quota). Not
`/data` alone: the `data` volume has no limit on this product (M0.6:
Fxfs's Inspect shows no `bytes_limit`), but a product may cap it
(fshost's `data_max_bytes`), and the store would then report the cap. It
checks on its existing update-check timer, and before it stages an
install, an update or a system update.

- **Warning** below the smaller of 10% of the disk and 2 GiB free;
  **critical** below 500 MiB. One notification per crossing, with
  hysteresis (cleared only above the threshold plus 10%), never repeated
  while it stays low.
- Text: "Disk almost full: 800 MB left. Remove apps or files you do not
  need in Settings > Apps or Files." No action button: a notification's
  actions come back to its sender (`Notifier`), and the store cannot open
  Settings. The same gap is already recorded for the Store's
  updated-apps notification (Epic P follow-ons); one fix serves both.
- An install's size is not known before fetching (M0.6): a package's
  `meta/contents` lists content hashes, not lengths, and the resolver
  learns lengths blob by blob. The native fix is publish-time: the
  catalogue (`camellia_catalog`, `make_catalog.py`) records each listing's
  size, and the store refuses an install that would leave less than the
  critical threshold. That is a P follow-on (catalogue format), not M1;
  M1's check before staging uses the threshold alone.

## 6. Security and routing

| Component | Uses | Exposes |
|---|---|---|
| `camellia_monitor_app` (`#monitor`) | `fuchsia.kernel.Stats`, `fuchsia.kernel.RootJobForInspect`, `fuchsia.memory.attribution.plugin.MemoryMonitor`, `fuchsia.memorypressure.Provider`, `fuchsia.diagnostics.ArchiveAccessor`, `camellia.apps.AppControl`, storage `data`, plus every app's set (WindowSelf, Library, Theme, fonts, icons) | nothing |
| `camellia_monitor_applet` (the panel's `monitor`) | `fuchsia.kernel.Stats`, `fuchsia.memorypressure.Provider` (the WM offers both to `#shell`, the panel to `#monitor` alone), plus an applet's drawing set | nothing |
| `camellia_app_host` | unchanged | + `camellia.apps.AppControl` |
| `camellia_wm` | + `AppControl` and the platform protocols above, **only to offer them to `#monitor`** | + `OpenMonitor` |

- **`AppControl` reaches the monitor alone.** It follows `AppRestarter`'s
  route exactly: `#camellia_app_host` → `#camellia_wm` only
  (`camellia_session.cml`) → `#monitor` only (`camellia_wm.cml`). Only the
  WM can create children in its collections, and it creates only the
  monitor's fixed URL in `#monitor` (`privileged.rs`). The WM already holds
  equivalent authority (`AppActivator.CloseApp`).
- **It can reach only user apps.** An app id, never a moniker or koid
  (`camellia_apps::is_app_id`); the app host acts only on the logged-in
  account's `#elements`, `#files_app`, `#applets`. Settings, the Store,
  About, the monitor, the shell, the file chooser, the files service and
  every system component are out of reach. No root-job kill anywhere.
- **`RootJobForInspect` is read-only**: inspect, enumerate, get property.
  No kill, no read of process memory. memory_monitor2 itself holds it
  (and memory monitors do in user builds).
- **ArchiveAccessor** reads every component's Inspect: the session's is
  archivist's unfiltered pipeline (M0.4). A narrower one is not available
  without a platform change: assembly accepts only the pipeline names
  `feedback`, `previous_boot`, `lowpan`, `legacy_metrics`
  (`diagnostics_config.rs`). Accepted for M1, because the monitor is a base,
  privileged, Camellia-built app whose selectors are compiled in (fixed
  paths: fxfs usage, netstack device counters, the APP components' frame and
  buffer counters), never taken from input. (The session also offers an
  accessor to the user layer, from its parent; that offer has no source in
  F33 -- §10.4 -- and stays unresolved: resolving it would hand every app a
  system-wide reader.) A Camellia-only filtered pipeline is a
  follow-on if a release product wants it (P0d).
- **App sizes add no route** (§5.6): `Apps.GetStorage` is on the protocol
  Settings already has, `AppRemover.StorageUsage` on the one only the store
  has, `AppStorage.Usage` on the one only the app host has. Each answers
  for the logged-in account only (the account check `RemoveApp` does), and
  returns byte counts, never paths or names. The Disk card names no other
  account (other volumes are summed).
- **The platform route (M1 step 1, built):**
  - `camellia_monitor_app/meta/camellia_monitor.core_shard.cml` (Camellia's
    tree, injected by `//local/BUILD.gn` like the store's and the accounts
    daemon's shards): `RootJobForInspect` from core's parent and
    `MemoryMonitor` from `#memory_monitor2`, to session-manager, both
    `source_availability: "unknown"`.
  - Blessed `session-manager-monitor.patch`: `session_manager.cml{,.golden}`
    offers both on to `#session`, optional.
  - Blessed `component-policy-monitor.patch`: **component_manager's
    security policy allowlists `RootJobForInspect` by moniker** (base:
    feedback, memory_monitor, memory_monitor2, memory_pressure_signaler;
    eng: toolbox), so the eng policy names
    `/core/session-manager/session:session/camellia_wm/monitor:monitor`.
    M0 missed this; found writing the patch. Routing alone would have
    resolved and then been refused at use.
  - Eng only today, like the other component-policy patches; P0d decides
    for userdebug and user (it would need the base or userdebug policy).
- **A routing unit test** (like F0's applet manifest test): `AppControl`,
  `RootJobForInspect`, `MemoryMonitor` and ArchiveAccessor reach
  `#monitor` and nothing else under the WM; the applet's offers are
  exactly its two.
- What the monitor shows about other components is what `ffx component
  list` and `ffx profile memory` show on an eng build. Any account may open
  it.

## 7. Performance

- Monitor closed, applet off: nothing runs.
- Applet on: one `GetCpuStats` per second; pressure is pushed.
- Monitor open: §5.1's table; budgets: snapshot < 50 ms of memory_monitor2
  CPU per 5 s, walk < 1 ms per 2 s, ArchiveAccessor < 20 ms per 2 s. Over
  budget, the interval grows (snapshot to 10 s), never silently.

## 8. Open questions (operator)

1. **Release builds (P0d)**: routing `RootJobForInspect` and
   `MemoryMonitor` to the session in userdebug and user products.
2. **GPU utilisation** after W6, if the Intel driver exposes counters.
3. **Per-account quotas** (later, Epic U): default size, the Settings >
   Accounts control, what an app sees when full.
4. **Opening a Settings page from a notification or the monitor**: one
   mechanism for the low-space warning, the Disk card and the Store's
   updated-apps notification.

## 9. Plan and tests

**M0 -- spike (FEMU), before code: done 2026-12-18, findings in §10.**

1. `GetAbridgedSnapshot` from the session: cost in memory_monitor2
   (its own Inspect / trace), size, and that user-layer apps appear as
   principals with their job koids once logged in.
2. Graphics memory: do the snapshot's bucket definitions sum sysmem per
   principal, or does the monitor sum `sysmem-*` VMOs itself?
3. `ZX_INFO_TASK_RUNTIME` on a job: aggregated over live **and exited**
   processes? The walk's cost.
4. ArchiveAccessor from the session: system-wide or session-scoped; one
   selector request for all apps' `presents_total`; netstack3's per-device
   rx/tx counters and their selector; any Fxfs / block byte counters.
5. `RemoveElement` on an app whose UI thread is blocked ends its process
   within the framework's stop timeout.
6. Storage: the selector for Fxfs's `fs.usage` / `fs.volumes` from the
   session; whether a package directory reports `storage_size` for its
   blobs; that `QueryFilesystem` on the store's `/data` reports the whole
   filesystem (no limit on the `data` volume); a folder walk's cost on a
   large `AppData` folder; whether pkg-cache tells the store an install's
   size before fetching.

Findings go in §10 and may change §4.

**M1 steps**, each building and green:

1. The platform patch (done, 2026-12-18; the routing test moves to step 3,
   which creates the route inside Camellia it checks).
2. `AppControl` in the app host (done, 2026-12-18; §10.1).
3. `OpenMonitor`, `#monitor`, the chord, Settings > Keyboard (done,
   2026-12-18; §10.2).
4. The app's model crate, pure and unit-tested: CPU deltas (descendant
   jobs summed, negative deltas clamped), classification (§5.4), snapshot
   parsing, the Inspect readings (frames, buffers, fxfs, netstack), ring
   buffers. The runtime's per-window `buffer_bytes` (and `wgpu_fuchsia`'s)
   lands first, alone (behaviour-neutral, Inspect only). (Done,
   2026-12-18; §10.3.)
5. The app: Resources, then Apps, then Processes (done, 2026-12-19;
   §10.4).
6. The applet and its catalogue entry; Settings > Dock & Panel (done,
   2026-12-19; §10.6).
7. App sizes: the store's package sizing (unit-tested over a fixture
   `meta/contents`), `AppStorage.Usage`, `AppRemover.StorageUsage`,
   `Apps.GetStorage`, the Settings > Apps fields (done, 2026-12-19;
   §10.8).
8. The store's low-space check (threshold and hysteresis as a pure,
   unit-tested function) and its notification (done, 2026-12-19; §10.9).

**Tests.**

- Unit: the model crate; the routing test; the applet catalogue test.
- **Hermetic** (`camellia_app_host_tests`, step 2): `ForceQuit` and
  `Quit` end an app and it starts again at once; `Quit` on an app that
  declines returns `declined` and a `ForceQuit` then ends it; not-app-ids
  and nobody logged in are refused. (Planned as WM e2e cases with a
  `decline_close` / `block_ui` puppet; dropped in step 5, §10.4: the WM's
  realm has no app host, and a blocked app is the WM's close deadline,
  already unit-tested.)
- **T3 scenarios** (`testing/golden/scenarios.toml`): `monitor_chord`
  (opens it; Resources crop with graphs and numbers masked),
  `monitor_force_quit` (Force Quit on Hello, confirmed; Quit on the
  multi-window fixture, declined; the declined dialog's Force Quit; each
  waited on in the WM's window list and the monitor's `root/ui`),
  `monitor_applet` (turn it on, wait for it to start and read the pressure
  level, open its popup, dismiss it; no crop, its figures are live), and
  `applets_page`'s golden with the applet's off row.
- Storage: `AppStorage.Usage` by unit tests over a temporary folder
  (known files, expected sums; an app id that escapes is refused; the
  entry budget, the deadline, a file that goes mid-walk); a T3
  `settings_app_size` (as built, §10.8: known files in an app's folders,
  read through `store-ctl size`, which calls what Settings calls; no
  crop); the low-space path by unit tests of `space.rs` and the T3
  `store_low_space` over `store-ctl disk simulate` (eng only), since
  filling the emulator's disk is not a test.
- Matrix run (`--only matrix`) for the app at the three scales: not done
  (§11): the monitor has no entry in `matrix.toml`; it was checked by hand
  at 1.35 (§10.4).

## 10. M0 findings (2026-12-18, FEMU, workbench_eng.x64, F33)

Measured on the running emulator with the `Golden` account logged in, and
from the F33 source. The design above already reflects them.

**M0.1 memory_monitor2 from the session.**
- Running: `core/memory_monitor2` (workbench selects V2).
- Apps are attributed: launching Hello through the launcher produced the
  principal `core/session-manager/session:session/user:session/
  elements:org.camelliadesktop.CosmicHello`, attributor
  `component_manager`, its process listed, Private 2.21 MiB, Scaled
  10.16 MiB, Total 78.60 MiB. The child name is the app id, as §5.4
  assumes. With no app running the user layer's components are not
  started (`element_manager` is `Unresolved`), so none appear: correct, not
  a gap.
- 147 principals on an idle desktop.
- Cost: `ffx profile memory components` took 2.66-2.80 s against an
  `ffx target echo` baseline of 2.65 s, so the snapshot plus its transfer
  and formatting is about 0.05-0.15 s on FEMU. Well inside a 5 s interval;
  the monitor's `snapshot_ms` histogram gives the real figure.
- Still to route: memory_monitor2 exposes `MemoryMonitor` to `core` only
  (its core shard), hence the blessed patch (§6).

**M0.2 Graphics memory.** Not from attribution: Hello's
`WinitFuchsiaSurface:0..2` and `sysmem-ext WinitFuchsiaSurface:` VMOs show
0 B committed in its principal; the pages are in sysmem's pool
(`SysmemContiguousPool`, 136.5 MiB scaled, charged to goldfish-display).
Snapshot VMO records carry committed and populated bytes only, no size.
The runtime already publishes per window `buffer_pool/pool_size = 3` and
`envelope` 768 x 1024, so it knows its allocation; M1 adds an explicit
`buffer_bytes` (§4.1).

**M0.3 CPU.** A job's `ZX_INFO_TASK_RUNTIME` covers its own processes, live
and exited, not its child jobs (`zircon/kernel/object/job_dispatcher.cc`,
`GetTaskRuntimeStats`, `exited_process_runtime_stats_`): sum descendant
jobs, clamp negative deltas. 137 jobs, 136 processes; a full walk with
memory reads (`ps`) is below ssh's ~2.6 s noise floor, so < ~0.1 s
including process start (an upper bound; the precise cost is measured in
M1).

**M0.4 Inspect.**
- The session's `fuchsia.diagnostics.ArchiveAccessor` is archivist's
  unfiltered pipeline; custom filtered pipelines are a closed set in
  assembly (§6). **Corrected in step 5 (§10.4):** in F33 it reaches the
  session only inside the `diagnostics-accessors` dictionary; M0 read it
  with `ffx`, which has its own route, and a plain `from: "parent"` offer
  has no source.
- Frame counters: per window, `root/windows/<koid>/present_pipeline/
  presents_total` (Hello: 6 after opening, then 0 per second idle).
- Network: netstack3 publishes per device `Name`, `Counters/Rx/TotalBytes`,
  `Counters/Tx/SentBytes` under `root/Devices/<id>` (§4.4).
- Disk: Fxfs publishes `fs.usage` (total 10 GiB, used 694 MB),
  `fs.volumes/{blob, data, camellia-user-<id>}/used_bytes` (and
  `bytes_limit` only when a volume has one; none here), and per store
  `device_read_ops` / `device_write_ops`.

**M0.5 Force Quit on a frozen app.** No Camellia app declares a `lifecycle`
stop event, so when its component stops the ELF runner kills its job at
once (`src/sys/lib/elf_runner/src/component.rs`, `stop`, the no-lifecycle
branch); a blocked UI thread cannot delay it. A component that declared one
would be killed after component_manager's 5 s `DEFAULT_STOP_TIMEOUT`. (The
planned T4 case with `block_ui` was dropped in step 5, §10.4: the app
host's hermetic test and `monitor_force_quit` cover it.) Also seen: closing
Hello's only window (`Mod+Q`) removed its element (`elements:` empty
afterwards), so `Quit` ends the component too.

**M0.6 Storage.**
- A package file's `storage_size` equals its content size (`du` vs `ls -l`
  inside `camellia_store`'s `/pkg`: `camellia_store` 1,536,152 B / 1504 KiB;
  `libvfs_rust.so` 7,530,904 B): app sizes are uncompressed (§5.6).
- The `data` volume has no limit on this product, but fshost's
  `data_max_bytes` can impose one, so the low-space check reads the
  account's volume (§5.7). On a volume without a limit Fxfs's
  `QueryFilesystem` returns the filesystem's totals
  (`FxVolume::filesystem_info_for_volume`); read from source, since the
  device has no `df`.
- An install's size is not known before fetching (`meta/contents` has no
  lengths); a publish-time catalogue field is the fix (§5.7, P follow-on).
- Not measured: a folder walk on a large `AppData` (FEMU's account volume
  holds 200 KB). `AppStorage.Usage` has a deadline (10 s) and an entry
  budget (200,000); its unit tests cover both.

**What changed in the design because of M0:** graphics memory moved from
attribution to the runtime's Inspect; CPU sums descendant jobs; the
low-space check reads the account's volume, not `/data`; app sizes are
labelled uncompressed; pre-install size checks became a catalogue
follow-on; ArchiveAccessor's breadth is accepted and recorded.

### 10.1 Step 2: `AppControl` (2026-12-18)

- **`stop_app` was split, not rewritten.** It is now `stop_app(.., Ending)`:
  `ask_to_close` (the WM's `AppActivator.CloseApp`, skipped for
  `Ending::Force`), then `end_app` (`RemoveElement`, `DestroyChild` of
  anything left, the applet). Uninstall and restart pass `Ending::Ask`
  and behave as before; it returns `Stopped { app, applet }` so Force Quit
  of an app whose only running part is its applet answers truthfully.
- **The WM's side is unchanged.** The WM closes windows (close
  arbitration, deadline, the second press); only the app host ends
  components. Quit is that split's existing composition; Force Quit skips
  the WM entirely, so a hung app or a wedged WM cannot delay it.
- **A race fixed in the shared path.** `RemoveElement` answers while the
  child is still being destroyed; `stop_app` could find it half-gone and
  get `InstanceNotFound` from `DestroyChild`, reporting `FAILED` (uninstall:
  `STOP_FAILED`; restart: `FAILED`) for an app that had ended. Already gone
  is now success. Found by the new hermetic test.
- **No removal mark.** Unlike uninstall, Quit and Force Quit do not refuse
  launches meanwhile; they wait for a launch in flight and drop it from the
  coalescer, so a relaunch right after a Force Quit starts the app afresh
  instead of joining the ended launch.
- **Malformed ids are refused** with `camellia_apps::is_app_id`
  (`NOT_RUNNING`): only `org.camelliadesktop.*` children of the user layer's
  collections can be named, never `..` or a system component.
- Tests: `app_control_outcome` (unit, every `stop_app` result) and the
  hermetic `quit_and_force_quit_end_an_app_and_it_can_start_again_at_once`
  (the fake WM declines for ProbeB). Routing to `#monitor` comes with step 3.
- Seen, not changed: the coalescer joins a finished launch across a logout
  and login within Dt (1 s), answering success without launching. A real
  login takes longer than that; the test waits past Dt as the existing
  login test does.

### 10.2 Step 3: `OpenMonitor`, `#monitor`, the chord (2026-12-18)

- **The route, end to end.** `camellia_session` offers `AppControl` (from
  the app host) and `RootJobForInspect`, `MemoryMonitor`, `kernel.Stats`,
  `memorypressure`, `ArchiveAccessor` (from its parent, optional; step 5
  moved it to `parent/diagnostics-accessors`, §10.4) to the WM
  alone; the WM offers them to `#monitor` alone and uses none (it also
  offered `net.interfaces.State`, which the app never used; removed in
  §10.7).
  `src/routing.rs` in the app holds the chain from the core shard through
  `session_manager.cml`, the session and the WM to the app's manifest, and
  the eng policy's exact moniker.
- **A skeleton app, so the route is proven now.** `camellia_monitor_app`
  (base, `cpu` render backend: text and graphs need no GPU, and no Vulkan
  route) shows one harmless call per route (`src/probe.rs`). On FEMU,
  logged in: kernel statistics answered; `RootJobForInspect` was accepted
  by the security policy, enumerated the root job's children, read its
  runtime, and its handle **lacks `ZX_RIGHT_DESTROY`**; memory_monitor2
  answered `GetSystemStatistics`; the app host logged the probe's
  `Quit` of a non-existent app id and answered `NOT_RUNNING`.
- **The memory attribution FIDL's visibility** (Bazel-migrated, closed):
  `//src/camellia:__subpackages__` added in `BUILD.bazel`, `BUILD.gn`
  regenerated with `fx bazel2gn`, both in `bazel-visibility.patch`.
- **The chord** is in the hotkey table (`Action::Monitor`), which posts
  `WindowOpenMonitor` with no responder, so the chord and
  `WindowManager.OpenMonitor` share one handler. Bound in `defaults.ron`
  (a new key, no value changed) and listed in Settings > Keyboard.
  `wm-ctl monitor` calls `OpenMonitor`.
- **Seen on device:** the chord opens one window with chrome; again raises
  it (`M1: the System Monitor is open; activating`); `Mod+Q` closes it and
  the WM destroys the child. The dock showed the window with the generic
  icon while open: the monitor is not in the library yet. Its library entry
  (a `camellia:monitor` verb, as the Store's `camellia:store`, so the
  launcher finds it) and icon go with the app in step 5.
- Tests: the routing test (5 cases), `Action::parse("monitor")` and the
  packaged binding in the WM's config test, and the T3 scenario
  `monitor_chord` (chord, chord again, `wm-ctl monitor`: one focused
  window; `Mod+Q`: none).

### 10.3 Step 4: `buffer_bytes` and the model crate (2026-12-18)

- **`buffer_pool/buffer_bytes`** (runtime, per window): the bytes the
  current buffer generation holds -- the sum of sysmem's VMO sizes (what
  `get_size` returns, stride and envelope included) on the CPU path, the
  imported Vulkan allocations (`GpuSwapchain::buffer_bytes`, each image's
  `vkGetImageMemoryRequirements` size) on the GPU path. Per generation like
  `pool_size`: set at allocation, kept across `adopt_carry`, 0 when B12b
  releases the pool. On FEMU Hello read 9,437,184 (3 x 768 x 1024 x 4),
  0 while minimized past the release delay, and 7,077,888 when restored
  (the wake rebuild allocates a tighter 768 x 768 envelope): the figure is
  the allocation as it is, not as it was.
- **`camellia_monitor`** (the model, a library so the step 6 applet shares
  it): the modules are listed in its README. Decisions taken while writing it:
  - **Memory is the platform's arithmetic.** `attribution_processing` (what
    `ffx profile memory components` uses) resolves the snapshot; the crate
    adds only what the CPU walk needs. It validates first: the platform
    code unwraps fields memory_monitor2 always sets, and a monitor must
    not crash on a malformed answer.
  - **A principal's jobs stop where another principal's claim starts**,
    the rule attribution itself follows (a direct claim beats a propagated
    one). Without it component_manager's job would carry every
    component's CPU.
  - **A counter that goes backwards has no rate** (`rate::Rates`), which
    covers a restarted app's frame counter and a component whose child job
    ended (§4.2's clamp) with one rule.
  - **Classification takes the child name as the app id** without
    re-validating it: the app host's `AppControl` validates whatever the
    monitor sends.
  - **Account volume naming moved** to `camellia_session_client`
    (`VOLUME_PREFIX`, `volume_name`); the accounts daemon re-exports it.
    The Disk card's "You" needs the logged-in account's id, which the
    monitor does not have yet: step 5 decides between routing
    `SessionObserver` to `#monitor` and leaving "You" inside "Accounts".
  - The zstd crate needs `//third_party/zstd` linked, as memory_monitor2
    does.
- **Measured on FEMU** (the skeleton's probe ran the crate on a real
  system, Hello open): 134 principals, Hello the one app; the abridged
  snapshot is 234 KiB, read in 55 ms (wall time, memory_monitor2's work
  included) and attributed in 25 ms in the monitor; the
  `ZX_INFO_TASK_RUNTIME` walk of the whole job tree took 702 us for 121
  jobs and reached all 121 jobs the snapshot named, so the two join by
  koid. The walk meets §7's 1 ms; the snapshot is at §7's 50 ms, and its
  5 s interval (≈1.6% of one core while the Apps or Processes page is
  shown) stands, with the `snapshot_ms` histogram in step 5 to watch it.
- Tests: `camellia_monitor_tests` (25 cases: every module, the snapshot over
  a fixture with nested and claimed jobs, a part and shared memory, a
  round trip through the socket's encoding, and the refusals), the
  runtime's `buffer_bytes_is_published_and_cleared_on_release`.

### 10.4 Step 5: the app (2026-12-19)

- **The pages.** Apps (name, CPU, memory, graphics bytes and renderer,
  frames per second; Quit, Force Quit with a confirmation, the declined
  dialog offering Force Quit), Processes (the component tree grouped as
  your apps, session, system; search, sort by memory or CPU, a row expands
  to its moniker and processes, an app row to "Quit app"), Resources (CPU
  graph and per-core meters, memory with the platform's breakdown and the
  pressure level, Disk with the volume breakdown and activity, Network per
  interface). Graphs are a small custom widget drawing quads
  (`src/graph.rs`): the tree's libcosmic has no `canvas` feature, and
  bars per sample need nothing more. A source that fails says so once in a
  caption ("Not available on this system: ..."), never a blank card.
- **Sampling** runs on the runtime's worker (`src/sampler.rs`) and only
  for the page shown: the runtime now publishes the main window's park and
  wake (`visibility::watch_main_window`), since iced drops winit's
  `Occluded`. Minimized, it stops: `samples_total` held at 160 over 8 s.
- **`ArchiveAccessor`'s real route (M0.4 corrected).** The first build
  read zero trees in 0 ms: `ffx component route` showed
  `RouteSourceNotFound` for the session's accessor. F33's
  `session_manager.cml` offers archivist's accessors to `#session` only
  in the `diagnostics-accessors` dictionary, so the session now offers
  `from: "parent/diagnostics-accessors"` to the WM (route: Success,
  `bootstrap/archivist`), and the routing test holds it. A missing
  accessor route answers an empty snapshot rather than an error, so the
  sampler calls `WaitForReady` once to turn it into a logged failure.
  The session's existing accessor offer to `#user` (from parent) resolves
  nothing either; left so (§6).
- **"You" on the Disk card**: `SessionObserver` (and `Library`, for app
  names and icons) now reach `#monitor`, optional, from the WM. The card
  lists "You" only once the account's volume is in Fxfs's tree and "Other
  accounts" only when there are any, so a zero is always a measurement.
  On FEMU fxfs reports `used_bytes: 0` for the Golden account's volume
  (14 nodes), and the card shows that.
- **The snapshot budget (§7) is enforced.** The sampler reads
  memory_monitor2's job `cpu_time` (its job found once from the snapshot's
  own principal) before and after each snapshot: `snapshot_cpu_us`; over
  50 ms the interval goes to 10 s, logged, and back at the next cheap one
  (`snapshot_interval_s`). FEMU: 39 to 81 ms per snapshot, so the
  interval moves between 5 s and 10 s there; the NUC (H0) measures it for
  real. Other readings: `snapshot_ms` 80-160 ms wall time, the job walk
  0.4-6.4 ms (with processes, on the Processes page), the accessor read
  under 8 ms.
- **`camellia:monitor`** is a library verb with its own entry (System
  Monitor, `utilities-system-monitor`), so the launcher and the dock open
  it through `OpenMonitor`, like Settings and the Store.
- **Tests.** Unit: `camellia_monitor_app_tests` (formatting, row building
  and filters, graph spans, the sampler's schedule and budget, the routing
  test, now also over `session_manager.cml`), the runtime's main-window
  watcher. T3: `monitor_force_quit`, waiting on the monitor's own
  `root/ui/{apps_listed, last_action}` and the WM's window list. The puppet
  `decline_close` / `block_ui` and WM e2e cases of §9 were dropped: the
  chain that matters (monitor → app host → WM → element) is covered by the
  app host's hermetic test and the scenario, and a blocked app is the
  WM's close deadline, whose answer after deadline + grace is unit-tested
  (`the_run_answers_after_the_deadline_and_grace_whatever_happens`).
- **Harness fix**: `--probe` of a `stable_regions_only` scenario whose
  crop follows a mark resolved the crop without the marks
  (`golden_test.py`).
- On device (FEMU, scale 1.35): Hello at 9.7 MiB, 9.00 MiB of buffers on
  the CPU; Quit ended it in about 130 ms, Force Quit in about 24 ms.

### 10.5 Operator review of step 5 (2026-12-19)

Decided with the operator after using the app:

- **It opens on Resources**, first in the side bar (Resources, Apps,
  Processes).
- **Resources' charts record on every page** while the window is shown
  (the machine figures each second, fxfs and netstack every 2 s); a page
  change restarts only the page's own rates. Minimized, everything still
  stops. Seen on FEMU: the CPU and memory charts run unbroken across a
  minute on Apps.
- **The memory chart is the accent colour**, so the total no longer reads
  as "Apps and services" (purple in the breakdown).
- **"Frames" is "Presents/s"**: what the runtime counts, Flatland presents
  of the app's own windows. A web page's presents are WebEngine's own
  Flatland session and are not in the browser's figure.
- **Graphics memory is sysmem's own account**, not the runtime's estimate:
  each collection's `size_bytes` x `vmo_count`, counted in full for every
  app one of whose processes is a client (the process koids from the
  snapshot's principals; Scenic's and the WM's processes belong to no app,
  so a window's buffers count once). The CPU runtime (through
  `fuchsia-framebuffer`) and the GPU path already tag their allocations
  with `SetDebugClientInfo`; sysmem records it under
  `collection-at-allocation-*`. FEMU: Hello 9,437,184 bytes and the
  multi-window fixture 15,728,640, exactly what sysmem's tree sums for
  their processes; the accessor read stays under 8 ms with sysmem's
  selectors added. Memory a GPU driver allocates outside sysmem lives in
  the app's own processes and is in its Memory figure.
- **WebEngine is not folded into the browser.** Chromium's
  `context_provider` is a child of core and starts each `web_instance` in
  its own collection, so its memory and CPU are its own principal
  (Processes, System). The Apps page says so in its caption. A browser that
  launched `web_instance` as its own child would get attribution for free;
  that is a browser change, not a monitor one.
- **The memory column** stays the app's scaled share of its own
  processes' committed memory (§4.1), now said in the caption.

### 10.6 Step 6: the applet (2026-12-19)

- **`camellia_monitor_applet`**, the panel's static child `monitor`
  (F0's pattern: lazy, started and stopped with the layout, relaunched with
  backoff). In the bar, 48 x 36: two sparklines of the last 20 seconds, CPU
  (accent) over memory (purple; the warning or destructive colour while the
  pressure level is not normal). The popup: the last minute's graphs, CPU
  and memory used, the pressure level and "Mod+Shift+Escape opens System
  Monitor". Inspect `root/monitor_applet/{samples_total, cpu_percent,
  memory_percent, pressure, popup_open}`.
- **No "Open System Monitor" button** (operator). Opening the monitor
  needs `WindowManager.OpenMonitor`, which no applet may hold, and the app
  host's `Launcher` refuses verb entries. The other paths -- the app host
  forwarding verbs to the WM through a new `AppActivator` method, or the
  panel drawing the applet itself -- were offered and declined; the first
  remains the way to close the gap that verbs bypass the one launch path.
  The hint's text is fixed, so a rebound shortcut is not reflected.
- **Off by default**: the catalogue's `Applet` gained `shown`, `false` for
  the monitor, so `Layout::defaults()` and Settings' fallback for a zone a
  document does not name leave it off; Settings > Dock & Panel lists it as
  an off row ("System Monitor") at the foot of the right group and turns it
  on before the bell. The Settings test holds `shown` to the catalogue.
- **Routes**: the WM offers `fuchsia.kernel.Stats` and
  `fuchsia.memorypressure.Provider` to `#shell` (a collection offer, as
  F3's battery), the panel to `#monitor` alone. The routing test now holds
  both to `#monitor` and `#shell` in the WM, to the applet alone in the
  panel, and that the applet is offered nothing else of the monitor's.
- **Shared, not copied**: `Pressure` moved to `camellia_monitor`
  (`pressure.rs`, with its words); the applet reuses the System Monitor's
  graph widget and formatting by path (`#[path]`, as the e2e tests share
  the settings store). Its own pure model is `readings.rs` (the bar's 24
  samples and the popup's minute).
- **Fixed in passing**: `format::bytes` printed "1024 MiB" (and would print
  "10.00 MiB") for a value just under a unit boundary; it now chooses the
  unit and decimals by what the figure rounds to.
- **Measured on FEMU**: the applet samples once a second (7 samples in 6 s
  windowed). **Under a fullscreen window it keeps sampling** (9 in 8 s):
  a covered panel is not parked, so the runtime's park signal never
  reaches it or its applets. The clock behaves the same; recorded as
  DEBT17 rather than changed here.

### 10.7 Review of steps 1-6 (2026-12-19)

An outside review of the uncommitted M1 work raised about forty findings.
Each was checked against the code before anything changed; most held, a
few were overstated, and two were the whole applet fleet's rather than
M1's. All were fixed in eight batches except where noted. The operator
decided two things: remove the unused network route rather than wire it,
and have the WM close **every** privileged window at logout.

**Sampler (the app) and the applet's source.**
- The visibility watch answers with the state now before any change; the
  loops did not take that first answer, so it ended the first tick's
  one-second wait at once and tick 1 measured rates over a few
  milliseconds. They take it before looping, and a message that changes
  nothing (the page already shown, a refresh, "still shown") goes back to
  waiting for the same deadline instead of starting a tick. (The review's
  "100% CPU busy loop on a closed channel" cannot happen -- the sender
  lives in a static -- but a closed watch is now simply ignored.)
- A refresh after an app ends no longer restarts the cadence (an extra
  machine and Inspect read): the next tick reads the snapshot and rebuilds
  the rows, whichever tick it is (`refreshed`).
- **A failure is a route only if the source never answered.** A source
  that fails before its first answer is not routed, and the page says so;
  one that fails after answering is reconnected and tried again in 2 s,
  doubling to a minute (`camellia_monitor::health`, shared with the
  applet). A timeout is never taken as a missing route. Before, one 2 s
  accessor timeout under load blanked Disk, Network, Presents/s and
  graphics memory for the window's life.
- The snapshot read has a 10 s timeout and a 16 MiB cap; a stalled
  memory_monitor2 had hung the whole sampler (pages and parking included).
- memory_monitor2's jobs (for the snapshot budget) were found late (the
  snapshot ran before the root job was asked for) and never again; now the
  root job comes first, and the jobs are found again whenever the snapshot
  names others (a restart).
- Tick 0 asked `GetCpuStats` twice (once for the core count) and threw a
  valid memory reading away; memory now comes at once (`Machine.cpu` is
  `None` until there are two CPU readings), and a memory error is logged.
- A pressure watcher that closes after answering leaves the level unknown
  (`Pressure(None)`, shown as a dash) and registers again; before, the last
  level stayed up for good, and "not known yet" was shown as Normal.
- One tick's updates go to iced as one `Batch`: one redraw, not four.

**Off the worker.** `run_on_worker` is the runtime's thread that also
presents and delivers input; the snapshot's decode and attribution (about
25 ms on FEMU) and the job walks (up to 6 ms) ran there. They run on the
sampler's own thread now (`Offload`: one thread for the app's life, since
`fasync::unblock` spawns one per call); only FIDL stays on the worker.
(The review's stack-overflow worry for the recursive walk does not apply:
Zircon bounds job nesting.)

**Untrusted input.** An app's window counters and sysmem's `debug_id` are
the apps' word; with debug assertions on, `u64::MAX` presents from two
windows panicked the monitor. Every sum over them saturates (a test feeds
`u64::MAX`). `validate` also refuses what `attribution_processing` would
panic or loop on: an unknown principal description, and a VMO ancestry with
koid 0, a job or process in it, or a cycle. Claim cycles are left to it, as
`ffx profile memory` leaves them; the producer is the platform's.

**Model.**
- A job given on (A gives J to B, B gives J to C) belonged to B and C both;
  only the end of the chain holds it now, as attribution's own rule.
- A process claimed directly is its claimant's, and no longer missing from
  its rows (nor counted for the job's holder too).
- `free_loaned_bytes` is free memory; it was counted as used.
- A core with no idle time made the CPU read 100%; such a reading is not
  compared. NaN shares and graph values draw and print nothing.
- An app's Total was summed across its principals, which counts what they
  share more than once; it was never shown, and is gone.
  `cpu::cpu_ns_of` was unused (the rows sum each job's rate) and is gone.

**Routes.** `fuchsia.net.interfaces.State` is no longer offered to or used
by `#monitor`; the routing test says it never is again, holds memory
pressure in the session to the WM and the user layer (WebEngine) only,
checks the eng policy names the monitor once and in `RootJobForInspect`'s
list (not `RootJob`'s), and the panel's test holds `kernel.Stats` and
`memorypressure` to `#monitor`.

**Privileged windows at logout (operator).** `CloseApps` leaves the
privileged windows out, so they never hold up a logout, but they survived
it, and the next account saw the last one's Settings pages, Store listing
and monitor (graphs, search, open dialog, last action). The WM now closes
Settings, the Store, About and the System Monitor, unasked, when the
logged-in account changes (logout or switch; a lock keeps them):
`close_privileged_windows`. T3 `logout_closes_privileged`.

**UI.** A question about an app that has gone (Force Quit?, did not quit)
closes; an answer stays. Quit from the Processes page waits for one in
flight. An app that ends leaves the Processes page too. Open rows are kept
by principal id (a part's name is not unique) and pruned. Not-measured CPU
sorts after 0%. The renderer shows when sysmem's figure is missing.
Network's headline is a dash until there is a rate. A graph or meter part
that meets the track's corner is rounded with it (the applet's 10 px lines
showed square corners). `per_second(9.96)` printed "10.0/s".

**The applet.** Its popup shows the pressure level as one word, so its line
never wraps, and makes room for the "Not available" caption only when there
is one: under Critical pressure with a caption, the last line was clipped.
Its bar holds 20 samples, two pixels each across its 40 px.

**Every applet's popups (the fleet's).** iced forgets a window only on
`window::Action::Close`. The runtime tears a dismissed popup's view down
and tells the app with `CloseRequested`, but the applets open popups with
`exit_on_close_request: false` and never close them on it, so each dismissed
popup stayed in iced's window list for the process's life, its view rebuilt
on every update (once a second for the monitor applet). `get_popup` and
every applet now open popups with `exit_on_close_request: true` (iced closes
it and the app hears `Closed`, which each already handles) and
`resizable: false` (T5a's resize border; only `get_popup` set it).

**App host.** `end_app` took a failed applet destroy for "no applet";
`AppControl` then answered not running. It now fails.

**A second pass** over the fixes found:
- A failed reconnect (`connect_to_protocol`) gave a source up even if it
  had answered before; it now goes through `Health` like a failed call.
  After a CPU read fails, the next reading starts the rates again instead
  of averaging over the outage.
- An error closing one privileged window skipped the others and the
  shell's relaunch; each failure is now logged and the loop goes on.
- The decompressed snapshot is capped at 128 MiB, eight times the
  compressed read's cap.
- A self-claim is never transferred (attribution's sharing), so the leaf
  rule now drops only claims that were given to the principal.
- A closed visibility watch leaves the sampler or applet shown, as its
  comment says; the applet's parked wait would otherwise have spun.
  Neither watch can close while the runtime lives.
- The app's pressure watcher stops once nobody reads its updates.
- Force Quit, like Quit, does nothing while an action is in flight.

Left as they are: the recursive job walks, because Zircon caps job
nesting at 32 (`kRootJobMaxHeight`) and they run on the sampler's thread;
and a graph narrower than its samples, which none is (a zero-width bar
draws nothing).

### 10.8 Step 7: app sizes in Settings > Apps (2026-12-19)

- **As designed (§5.6), one hop per protocol the caller already had.**
  `AppInfo.package_bytes` / `shared_bytes` come from the store:
  `sizes.rs` reads each version's `meta/contents` from the directory
  `packaged.rs` resolves, asks `GetAttributes` once per distinct blob, and
  `Packaged::update_sizes` totals each listed app against every other
  listed app the account sees (a package without `app.ron` is not listed,
  and its blobs are not read). It is read once per version.
  `Apps.GetStorage` (store) ->
  `AppRemover.StorageUsage` (app host, `RemoveApp`'s account check) ->
  `AppStorage.Usage` (files service, off its thread). The walk is
  iterative, follows no links, and stops with `IO` past 200,000 entries.
  The three methods share `camellia.files.AppStorageUsage`, which the Rust
  bindings flatten to `(data, documents)`.
- **Review fixes** (an outside review of step 7):
  - **Package sizes are read lazily**, at the first `Apps.List` (Settings >
    Apps, `store-ctl`), eight packages at a time, and kept per visible
    version (a version no longer visible is dropped; one whose read failed
    is tried again at the next list; the sizes are totalled against the
    versions visible after the reads, not before, and `List` reads the
    account again after them). Reading them with the metadata at boot
    delayed `PackagedApps` for a figure nobody may look at. Measured:
    the first list read 11 packages in 10 ms.
  - **A file that goes mid-walk is skipped**, not an error for the whole
    app: a running app's temporary files and atomic renames come and go
    while `AppStorage.Usage` walks (unit test with a hook that removes the
    file between listing and stat).
  - **The walk has a deadline** as §5.6 said: 10 s, the clock read every
    256 entries, beside the 200,000-entry budget (`IO` either way).
  - **Every app is measured at once**: Settings sends each `GetStorage`
    together (`join_all`), and the store runs up to eight walks side by side
    beside the connection's other requests (it served one connection's
    requests in turn, so `join_all` alone only queued them; the app host
    and files service already take each call on its own connection). The
    page shows the figures together, after the slowest walk or its 10 s
    limit; a client that closes meanwhile has its measurements dropped,
    not waited for. Settings also **drops an earlier load's
    answer** (`Request::Sizes { load, .. }`): an uninstall or a reopen
    loads again while the last measurement is in flight.
  - The app host checks the app id before `Usage`, as `AppControl` does.
  - Not changed: `camellia_monitor_app/src/format.rs` is included by
    `#[path]` in three binaries (a crate for one small file is not worth
    it yet); the app host has no hermetic test of `StorageUsage`'s account
    check, nor of `RemoveApp`'s it copies (tech_debt.md, DEBT18).
- **One page, not a page per app.** Settings > Apps is a single page with a
  section per app, so the folders are measured once per load, all apps at
  once, after the list is drawn (`Request::Sizes`); a figure shows a dash until
  it arrives, and one that could not be measured stays a dash without an
  error or a reload. Each section ends with App size ("Part of the system"
  for an image app), Shared with other apps (an installed app with any),
  Data and Documents. Every figure is a row's control, so the
  `apps_page` crop (labels, first apps) did not change.
- **`store-ctl size <app id>`** prints the same figures in bytes. T3
  `settings_app_size` puts 5 and 11 bytes in HelloWorld's two folders and
  reads them back through the whole chain.
- **Measured on FEMU** (the harness's account, nothing in any folder): the
  apps' packages are 17-32 MB uncompressed, of which 11-12 MB is shared
  (the runtime and libraries every libcosmic app links), so removing one
  app frees roughly its own 6-20 MB.

### 10.9 Step 8: the low-space check (2026-12-19)

- **As designed (§5.7), with three operator decisions.** `space.rs` is the
  pure part: low below the smaller of 10% of the disk and 2 GiB (never
  below critical, on a small disk), critical below 500 MiB, a level left
  only 10% above its threshold, and a notification only when the level
  gets worse ("Disk almost full: 800 MiB left. ..."; "Disk full: Only
  300 MiB left: apps cannot be installed or updated. ..."; critical
  urgency for the second, which replaces the first). `disk_space.rs` reads
  `QueryFilesystem` on `/user_state` (the account's `UserState.store`
  directory) or, with nobody logged in or if that fails, the store's
  `/data`, and keeps one `Notifier` connection so it can withdraw its
  notification once the level is ok again. An account change starts the
  next check from ok (and withdraws the last one's notification).
- **Operator decisions:** (1) below critical an install, an update or a
  system update is **refused** before anything is fetched, with a new
  `InstallError.NO_SPACE` ("Not enough space for X. Remove apps or files
  you do not need first." in the Store); the refusal follows the reading,
  not the level, so the hysteresis never refuses one; a reading that fails
  lets the install go on (logged). (2) The check runs on the **update
  timer as designed** (two minutes after boot, one after a login, then
  every 6 h) and before each install; no timer of its own. (3) The test
  hook is `Installer.SimulateFreeSpace` (store-ctl only, held in memory),
  beside `Installer.CheckDiskSpace` (`store-ctl disk`), which checks now
  and answers `DiskSpace` (total, free, level, simulated).
- **Inspect:** `root/disk_space/{free_bytes,total_bytes,level}`.
- **Tests:** unit (`space.rs`: thresholds, each level, the hysteresis
  both ways, hovering at a threshold notifies once, the words, refusal by
  the reading); T3 `store_low_space` (simulated 600 MiB: low and its
  notification; 100 MiB: critical, the notification replaced, an install
  refused `NoSpace`; 600 MiB again: low without a notification; cleared:
  ok, withdrawn). The harness gains a `notifications` step (`notify-ctl
  active`, contains / lacks).
- **Measured on FEMU:** Fxfs reports 10 GiB with 0.7 GiB used, so low is
  1 GiB and the real reading is ok. `QueryFilesystem` on the logged-in
  account's `/user_state` answers with the disk's totals (no per-volume
  limit): "disk space low -> ok (9.4 GiB free of 10.0 GiB)" after
  `store_low_space` cleared its simulation.
- **The `DiskSpace` struct reaches Rust as a tuple** (total, free, level,
  simulated), like `AppStorageUsage` in step 7.
- **Review fixes** (an outside review of step 8):
  - **A notification that fails to go out is owed, not lost.** The store
    keeps the level the user was last told of apart from the level
    (`space::told_after`): a notification goes out while the level is
    worse than the told one, and the told level rises only once it has
    gone out, so the next check sends it. A better level is what the user
    was told (critical, then low: nothing; critical again: news).
  - **The notifier connection is renewed.** On a transport error (the
    notifications service restarted) the store drops the connection and
    the notice id it posted on it, and sends once more on a new one; a
    failed `Close` drops them too. Checked by hand on FEMU: with
    `camellia_notifications` stopped (`ffx component stop`) after a
    notification, the next low reading logged `PeerClosed`, reconnected
    and posted "Disk almost full", and the clear withdrew it.
  - **One check at a time.** `check_disk_space` and `reset_disk_space`
    hold one lock across their awaits, so a logout that resets while a
    notification is being posted waits for it and then withdraws it,
    instead of missing the id and leaving it up for the next account.
    An install takes the install lock first, then this one; nothing takes
    them the other way.
  - **Under 1 MiB reads in KiB** ("Only 500 KiB left", not "0 MiB").
  - `SimulateFreeSpace` is on `Installer`, whose only client is
    `store-ctl`; ROADMAP_WM's P0d entry now says the route goes with it.

## 11. Close-out

**Done, 2026-12-19, in three commits on dev**: steps 1-6 and the applet
(`4dbc5ea`), app sizes (step 7, `156b4ea`), the low-space check (step 8,
`3cf5658`). `run_all.py` GREEN at each: 115, 116 and 117 scenarios, 69
unit packages.

**What shipped.**
- **The System Monitor** (`camellia_monitor_app`, `camellia_monitor`'s
  pure model) in its own privileged `#monitor` collection, opened by
  `Mod+Shift+Escape`, `WindowManager.OpenMonitor`, the launcher's
  `camellia:monitor` verb or the applet. Resources (CPU total and per
  core, memory with its pressure level, disk, network), Apps (memory, CPU,
  graphics buffers, presents per second, Quit and Force Quit) and
  Processes (the component tree, each component's processes). Sampling
  runs only while it is open, on the runtime's worker and the sampler's
  own thread; no daemon (§2.1).
- **`camellia.apps.AppControl`** in the app host: Quit (ask, by
  `AppActivator.CloseApp`) and Force Quit (`RemoveElement`) by app id,
  for the logged-in account's apps alone, routed to `#monitor` alone.
- **The platform's `RootJobForInspect` and memory_monitor2's
  `MemoryMonitor`** routed to the session by Camellia's core shard and
  eng policy patch (`session-manager-monitor`, `component-policy-monitor`,
  blessed); the runtime's per-window `buffer_bytes` in Inspect.
- **The panel's monitor applet**: CPU and memory sparklines, off until an
  account turns it on (Settings > Dock & Panel).
- **App sizes in Settings > Apps**: the package (uncompressed, each file
  once) and its shared part from the store, the account's data and
  documents by `Apps.GetStorage` -> `AppRemover.StorageUsage` ->
  `AppStorage.Usage`; no new route.
- **The store's low-space check**: the account volume's free space on the
  update timer and before every install, a notification when it gets
  worse, `NO_SPACE` below 500 MiB.
- **A privileged window closes at an account change** (§10.7): logging
  out never leaves Settings, the Store, About or the monitor to the next
  account.

**Tests.** Unit: the model crate, the monitor app, the applet and its
catalogue, the routing test, the WM's binding, `AppStorage.Usage`, the
store's sizes and `space.rs`, Settings' size loads. Hermetic: the app
host's Quit / Force Quit (`camellia_app_host_tests`). T3:
`monitor_chord`, `monitor_force_quit`, `monitor_applet`,
`logout_closes_privileged`, `settings_app_size`, `store_low_space`, and
`applets_page`'s golden with the applet's row; the harness gained a
`notifications` step.

**Measured on FEMU** (§10): memory_monitor2's snapshot costs 39-81 ms
of its CPU, around §7's 50 ms budget, so the enforced interval moves
between 5 s and 10 s there (the NUC measures it for real, H0); the job
walk takes 0.4-6.4 ms with processes, over the 1 ms budget on the
Processes page (§10.4); the accessor read is under 8 ms; Force Quit ends
a frozen app at once (no app declares a lifecycle stop); the first `Apps.List` read 11 packages' sizes in
10 ms; the account's volume reports the disk's totals (10 GiB, 0.7 used).

**Changed from the design.** Graphics memory from the runtime's Inspect,
not attribution (M0.2); CPU sums descendant jobs (M0.3); the low-space
check reads the account's volume, not `/data` (M0.6); app sizes are
labelled uncompressed and read lazily at the first list, not at boot
(§10.8); the planned WM e2e cases became the app host's hermetic test
(§10.4); the low-space test hook is an `Installer` method held in memory,
and installs are refused below critical (§10.9).

**Not done, and where it is recorded.**
- The scale matrix for the monitor (no `matrix.toml` entry; checked by
  hand at 1.35), and its sampling costs on the NUC: ROADMAP_WM.md, Epic M.
- Release routing of `RootJobForInspect` and `MemoryMonitor`, a filtered
  ArchiveAccessor pipeline, and `Installer`'s route: ROADMAP_WM.md, P0d.
- GPU utilisation (after W6), opening a Settings page from a notification
  or the monitor, an install's size in the catalogue, per-account quotas:
  ROADMAP_WM.md, Epic M follow-ons.
- Shell surfaces under a fullscreen window keep sampling (DEBT17); the app
  host's account checks have no hermetic test (DEBT18): tech_debt.md.

**Lessons.**
- **A concurrency fix at one hop is no fix if the next serves one call at
  a time.** Settings' `join_all` over one channel to the store measured
  apps one by one, because the store served each connection's requests in
  turn (§10.8); each hop's serving loop is part of the fix.
- **Record a state only after the effect it stands for.** The low-space
  check advanced its level before its notification was sent, so one
  failed send was never retried (§10.9): what the user was told is its own
  state, set on success.
- **An empty snapshot is not an answer.** Archivist's accessor offered
  from the wrong place returned nothing, not an error (§10.4; CLAUDE.md).
