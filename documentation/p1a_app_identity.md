# P1a — App identity and launch contract

Status: **done** (2026-10-31): step 1 (§1-8), step 2 the app host (§9-10). Epic P, ROADMAP_WM.md. Inputs:
U0 §7.4-7.5 (storage is keyed by the element's name; launches are named
randomly today), S0 §4 (both per-app folders are `storage` keyed the same
way; Open With delivers to a named app).

## 1. Goals and non-goals

Goals (step 1, this change):
- **One identity per app**: a reverse-DNS app id, `org.camelliadesktop.<Name>`.
  It is the `apps.ron` id, the libcosmic `Application::APP_ID`, the element's
  component name, and the window manager's `app_id` for every window the app
  opens.
- Every launch from the dock or launcher names its element with that id, so
  `/data` (and S0's `/documents`) is the same directory on every launch.
- The window manager reports `app_id` from the element's name, so a running
  window and its library entry meet on the app id.
- A test keeps each libcosmic app's `APP_ID` and `apps.ron` in step.

Goals (step 2, §9): `camellia_app_host`, the one launch path by app id,
beside `element_manager`, ready for S2 to deliver Open With documents.

Non-goals:
- Multi-instance apps. Every app is single-instance: a second launch
  brings the running one forward (the app host, §9),
  and CF refuses a duplicate child name anyway. Extra windows come from
  `WindowSelf.CreateToplevel`.
- App metadata in packages (P1). Until then `apps.ron` is the registry.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| Storage is keyed by moniker: `elements:<name>:0/data` | U0 §7.4 | The element name is the storage identity |
| `element_manager` uses the `element_manager`/`name` annotation, else a random 16-character name | `element_manager.rs:408` | Naming is the launcher's job |
| A component name may use `A-Z a-z 0-9 _ . -`, up to 1024 characters for a dynamic child | `cm_types` | A reverse-DNS id is a valid element name as-is |
| CF refuses a second child with the same name | CF | One instance per app id, enforced by the platform |
| libcosmic apps declare `APP_ID` | `cosmic::Application` | The app id already exists in the code; reuse it |
| `ffx session add` takes only `--name` (no other annotations) | `ffx session add` args | The golden harness can name an element but not title it |

## 3. Design

### 3.1 The id

`org.camelliadesktop.<Name>`, `<Name>` in UpperCamelCase without a
"Camellia" prefix (the domain already says it):

| App | id |
|---|---|
| Gallery (`cosmic_gallery_app`) | `org.camelliadesktop.CosmicGallery` |
| Hello (`cosmic_hello_app`) | `org.camelliadesktop.CosmicHello` |
| Windows (`cosmic_multi_window_app`) | `org.camelliadesktop.CosmicMultiWindow` |
| Play (`camellia_play`) | `org.camelliadesktop.Play` |
| Counter (`hello_world_app`) | `org.camelliadesktop.HelloWorld` |
| Settings (`camellia_settings_app`) | `org.camelliadesktop.Settings` |

Shell components carry ids too (`…Panel`, `…Dock`, `…Launcher`,
`…ClockApplet`, `…NotificationsApplet`, `…TestPuppet`) as their libcosmic
`APP_ID`; they are not in the library and are not launched as elements.

For libcosmic apps, `APP_ID` is the source and `apps.ron` repeats it. For
other apps (iced 0.14, the media client), `apps.ron` is the only source.

### 3.2 Launch

`camellia_apps::LaunchKind::Launch` carries the entry's id, URL and display
name. `winit_fuchsia_runtime`'s `Request::Launch` sends `ProposeElement`
with two annotations:

- `element_manager`/`name` = the app id (the element's component name);
- `camellia`/`title` = the display name, so a window that never sets its own
  title shows "Counter", not its URL.

A running app is activated instead (unchanged rule). If a launch races a
running instance, `ProposeElement` fails on the duplicate name and nothing
breaks.

### 3.3 The window manager's `app_id`

Each window records its `app_id` when presented:

1. the `element_manager`/`name` annotation, unless it is a generated name;
2. otherwise the component URL's leaf (an element proposed without a name,
   such as the e2e puppet).

A second toplevel inherits its parent's `app_id`. The Settings app, which
the WM launches itself into `#privileged`, gets `org.camelliadesktop.Settings`.
The snapshot (`WatchWindows`), the Inspect window list and the dock all use
this value.

**Titles no longer fall back to the element name.** A name is now an
identity, not a title. The order is: the window's own `SetTitle`, the
`camellia`/`title` annotation, the URL leaf. Window geometry stays keyed
by component URL (unchanged).

### 3.4 Keeping ids in step

A `camellia_apps` unit test checks that every library id is
`org.camelliadesktop.` + a valid component name, and that each libcosmic
app's `src/main.rs` declares the same `APP_ID`.

## 4. Test impact

- The golden harness launches each fixture under its app id (`name` in
  `scenarios.toml`), and window marks use app ids. So the tests use the
  same identity the dock and launcher do.
- `hello_world_app` sets no title, so its server-drawn title changes from
  the harness name ("ssd") to its URL leaf. Those goldens are re-blessed
  after inspection.

## 5. Performance

None: two annotations per launch, one string per window.

## 6. Security

The element name decides which storage an app gets, so it is set only by
Camellia's launchers from the library. An app cannot choose another app's
name: `fuchsia.element.Manager` is routed only to the WM and `#shell`
(and exposed from the session for `ffx`), never to `#elements`, and CF
refuses a name already in use.

## 7. Migration

Pre-release, no migration:
- per-user library overrides that list old ids (favourites) skip unknown
  ids with a warning;
- apps start with an empty `/data` once (every launch did until now).

## 8. Results (step 1, 2026-10-31, FEMU)

- `run_all.py`: build check, 31/31 unit and e2e packages, every golden
  scenario. The two scenes with `hello_world_app`'s server-drawn title
  (`floating_ssd`, `focus_pair`) and the matrix `ssd` scene in all six
  variants were re-blessed after inspection: the title reads
  `hello_world_app` instead of the harness name `ssd`, and nothing else in
  those crops changed.
- `launcher_keyboard` (open the launcher, type "hello", Enter) now requires
  a window whose `app_id` is `org.camelliadesktop.CosmicHello`: launcher →
  element name → WM `app_id`, end to end. `dock_click` launches through the
  dock the same way.
- By hand: two launches of Hello through the launcher, with a close between
  them, are both `elements:org.camelliadesktop.CosmicHello`; closing
  destroys the element. Same name, same storage (U0 §7.4 proved storage
  survives destroy and recreate under one name). `ffx component storage`
  addresses storage by instance id only, so a planted file could not be
  checked from the host.
- Unit tests: `camellia_apps` (id format, `APP_ID` held to `apps.ron`,
  launch spec), `camellia_wm` (`extract_app_id`, title order), dock click
  policy.

## 9. Step 2 — the app host (design, 2026-10-31)

### 9.1 What it is for

One component that starts apps by app id. It is the single launch path:
the dock, the launcher, WM hotkeys and Open With (S2) all go through it.
**Launch means "bring this app to me"**: a running app is brought forward,
switching workspace if it is on another one (as macOS does), and Open With
does the same. It
answers two questions only it can answer: "is this app running?" and
"connect me to something this app exposes" (S2 uses that for
`DocumentHandler`, S0 §4.4).

### 9.2 Facts

| Fact | Source | Consequence |
|---|---|---|
| `ProposeElement` creates the child (eager), opens its exposed directory, calls `ViewProvider.CreateView2` and the WM's `GraphicalPresenter.PresentView`, then replies | `element_manager.rs:163-250, 482-556` | When it replies, `elements:<id>` exists |
| It destroys the child when the WM closes the view controller | `element_manager.rs:540-556` | Closing an app needs nothing new |
| A duplicate name fails as `NotFound` (create fails, mapped from `NotCreated`) | `element_manager.rs:489-495` | A launch racing a running app is harmless but indistinguishable from a bad URL |
| An app with no `ViewProvider` is launched and not presented | `element_manager.rs:220-240, 517-521` | A hermetic test needs no WM |
| `fuchsia.component.Realm` is the session's own (offered `from: framework` to `#element_manager`) | `camellia_session.cml` | Another static child can be given it too |
| `Realm.OpenExposedDir` on a missing child fails `INSTANCE_NOT_FOUND`; a connection opened before the app serves its outgoing directory waits | CF | "Is it running" and "connect" are one call |
| `WindowManager.Activate(id)` switches to the window's workspace, un-minimizes, focuses and raises it | `wm.rs::activate_tile` | A dock click on an app open elsewhere already behaves like macOS |
| `WindowSelf.ActivateSelf` is advisory: on another workspace the window gets `attention`, not focus | `wm.rs::handle_activate_self` | An app cannot pull the user to another workspace; Open With must not rely on it |
| The WM's `launch:<url>` hotkey action proposes an element with no name (no default binding uses it) | `keyboard.rs:558` | It bypasses P1a ids; it becomes `launch:<app id>` |

### 9.3 Options

- **A. Replace `element_manager`** with a Camellia component that also
  serves `fuchsia.element.Manager`. One owner of `#elements`, but it
  re-implements view presentation and annotations that Fuchsia maintains,
  and `ffx session add` and the golden harness depend on that behaviour. No
  feature needs it.
- **B. A small app host beside it (chosen).** `element_manager` stays the
  only component that creates and destroys elements; the host launches
  through `ProposeElement` and only opens exposed directories.
- **C. Do it in the files service.** Mixes files with app lifecycle, and a
  `Realm` over the session would let the files service destroy apps.

### 9.4 Design

`camellia_app_host`, a static session child (lazy). Uses
`fuchsia.element.Manager` (from `#element_manager`), the session's
`fuchsia.component.Realm`, and `camellia.settings.Library` (id to URL and
display name). Serves `camellia.apps.Launcher`:

```fidl
library camellia.apps;

type LaunchError = flexible enum {
    /// No library entry with this id.
    UNKNOWN_APP = 1;
    /// The component could not be created or presented.
    FAILED = 2;
};

@discoverable
open protocol Launcher {
    /// Starts the app with this id, or, if it is running, brings its
    /// most recently focused window forward (switching workspace).
    flexible Launch(struct {
        app_id string:255;
    }) -> () error LaunchError;
};
```

S2 adds the document method to this protocol; inside the host it is
"Launch, then open the exposed directory and connect".

**Bringing forward is the WM's job, asked by the host.** The WM serves a
new protocol in `camellia.window`, routed only to the host:

```fidl
@discoverable
open protocol AppActivator {
    /// Brings forward the app's most recently focused window, as
    /// `WindowManager.Activate` does (workspace switch, un-minimize,
    /// focus, raise). An app with no window yet is ignored: its first
    /// window opens on the active workspace, focused.
    flexible ActivateApp(struct {
        app_id string:255;
    }) -> ();
};
```

Why not the app itself (`ActivateSelf`): that request is advisory, and the
WM rightly refuses to let an app switch the user's workspace whenever it
likes. The intent comes from the user's click (dock, launcher, Files), and
that click travels down a trusted chain (shell or Files, files service,
host, WM). The app only receives the file; libcosmic apps need no code for
either. The host gets `AppActivator`, not the whole `WindowManager`.

How it works:
- **Running?** `Realm.OpenExposedDir(elements:<id>)`: success means
  running, `INSTANCE_NOT_FOUND` absent. Any other error (`INSTANCE_CANNOT_RESOLVE`)
  is a **broken** child: `element_manager` creates the child before it
  resolves the URL and does not remove it when that fails. The host removes
  a broken child before proposing and after a failed proposal, so a retry
  starts clean; it is the only element the host ever destroys.
- **Launch:** look the id up in the library; propose the element with the
  name and `camellia`/`title` annotations (the code moves here from
  `winit_fuchsia_runtime::shell::launch`). `camellia:` verbs (Settings) are
  not elements and stay with the shell.
- **Running:** `AppActivator.ActivateApp(id)`.
- **One launch per id within Dt:** a `Launch` for an id within
  `launch_coalesce_ms` (structured config in the host's manifest, default
  1000 ms; not a user setting) of the previous one for that id, or while
  that one is still in flight, is answered as that launch: no second
  start, no second activation. A double click, or a dock click and Open
  With together, open the app once.
- **An app closing while we connect** shows up as the connection closing;
  S2 retries once through Launch.

Callers:
- launcher: `camellia_apps::launch_kind` as before -- a running app's
  window is activated with `WindowManager.Activate` (which switches
  workspace); otherwise `Launcher.Launch(id)`. The host's own bring-forward
  covers the window the launcher could not see yet;
- dock: keeps its click policy (running: activate the topmost window, or
  cycle to the app's next window if one is focused); its "not running"
  branch calls `Launcher.Launch(id)`;
- `camellia:` verbs (Settings) stay in the shell;
- WM hotkeys: `launch:<app id>`;
- `ffx session add` and the harness keep using `fuchsia.element.Manager`.

Routes: `camellia.apps.Launcher` to `#camellia_wm` (passed on to `#shell`)
and, in S2, to `#camellia_files_service`. `fuchsia.element.Manager` now goes
only to the host and the session expose (for `ffx session add`): nothing in
the WM or the shell proposes elements any more. `AppActivator` is offered
WM to host as a **weak** dependency, since the WM depends on the host for
`Launcher`.

### 9.5 Tests

- Hermetic (`camellia_app_host_tests`): the real host and `element_manager`
  in a test root with an `elements` collection, a fake `Library`, a
  recording fake `AppActivator`, and a probe app with no program and no
  `ViewProvider`:
  - `Launch(id)` creates `elements:<id>` and is not an activation;
  - three `Launch` calls at once create one child and are answered by one
    launch; another within Dt is joined too;
  - after Dt, `Launch` of a running app is one `ActivateApp` and starts
    nothing;
  - an unknown id and a `camellia:` verb are `UNKNOWN_APP`; a bad URL is
    `FAILED`, leaves no child, and fails the same way again.
  Quit-then-relaunch is not tested here: quitting is the WM closing the
  view, which this realm has none of, and destroying the child behind
  `element_manager`'s back makes its stale record tear down the relaunched
  child (not a path the session has). It is checked on device.
- Golden `launch_brings_forward`: Hello on workspace 1; from workspace 2 the
  launcher brings it back (`WindowManager.Activate`), and so does a
  `launch:<app id>` hotkey (the host's `AppActivator`), each with exactly
  one Hello window. `dock_click` and `launcher_keyboard` launch through the
  host.
- Unit: the coalescer (four cases, time passed in).

### 9.6 Performance and security

One extra FIDL hop per launch. The host holds the session's `Realm`, which
reaches every session child, as `element_manager` already does; it only
names `elements:<id>` children and never destroys any. Only the WM, the
shell and (S2) the files service are offered `Launcher`; apps are not.
`AppActivator` goes to the host only.

## 10. Results (step 2, 2026-10-31, FEMU)

- `camellia_app_host_unittests`: the coalescer (calls within Dt share one
  launch; a finished launch older than Dt is not joined; one in flight is
  joined however long it takes; ids are independent).
- `camellia_app_host_tests` (hermetic): as §9.5. It found that
  `element_manager` leaves a broken child behind when a URL does not
  resolve (the create succeeds, opening it fails), which would have made the
  next launch of that id report "running"; the host now removes it.
- `run_all.py`: build check, 35/35 unit and e2e packages, 34 golden
  scenarios, including the new `launch_brings_forward`.
- On device, the logs of that run show every path through the host: the
  launcher (`launched org.camelliadesktop.CosmicHello`), the dock, and the
  `launch:` hotkey on a running Hello (`AppActivator: brought ... forward`
  in the WM, `is running; brought it forward` in the host). Quit and
  relaunch: `launcher_keyboard` launches Hello through the host and closes
  it, and `dock_click` then launches it again under the same name.
