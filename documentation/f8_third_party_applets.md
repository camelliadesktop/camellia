# F8: third-party applets in the panel

Status: **done** (2026-11-26; decisions in §8, close-out in §9). Since
SEC3 ([sec3_ef_review_fixes.md](sec3_ef_review_fixes.md)): `EmbedApplet`
is on `camellia.apps.AppletHost` (the panel's alone), installed applets
share a third of the bar (the rest behind `<<`), and their popups are
bounded. Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F8. Builds on F0 (applets as the
panel's children, the layout from `panel.applets`, relaunch with backoff),
P1 (`app.ron`), P5 (the Store), P7 (permissions and grants), U4 (the user
layer), E6 (shell surfaces).

## 1. Goals and non-goals

**Goals**

1. An installed app may ship **an applet**: a component in its own
   package, declared in its `app.ron`, shown in the panel.
2. **Consent**: a new P7 permission, `panel.applet`. Installing from the
   Store is consent; Settings > Apps can revoke it.
3. **It runs where the app runs**: in the logged-in account's user layer,
   started by the app host, with the account's storage and **its app's P7
   grants** -- never inside the system shell's part of the tree. The panel
   embeds only its view.
4. **Containment**: a crash empties its slot (and F0's backoff relaunches
   it); a slot that never presents times out to empty; either way the
   panel and the other applets are untouched.

**Non-goals**

- An arranging page in Settings (the F0 follow-up); a per-applet "hidden"
  list. Revoking the permission is how an applet is taken off the bar.
- Applets taking the keyboard (popups never do, F4b §4.3).
- More than one applet per app.

**Acceptance** (the roadmap's): a test-package applet installs, shows after
consent, and a crash or hang leaves the panel intact.

## 2. Declaring one

`app.ron` gains an optional section:

```ron
applet: (
    component: "meta/weather_applet.cm",   // within this package
    width: 96,                             // logical px, 24..=240
),
permissions: [
    (name: "panel.applet", reason: "Show the weather in the panel"),
    ...
],
```

- `camellia_apps::metadata` validates it: the component a `meta/*.cm` path,
  the width in range, and **`panel.applet` declared exactly when an applet
  is** (as `privacy.network` is held to `network`).
- `panel.applet` joins `permissions::ALL`. It grants no capability; it is
  the consent to be shown.
- The library entry (`AppEntry`) carries `applet: Option<(component,
  width)>`, composed like the other metadata.

## 3. Running one

```
panel ── camellia.apps.Launcher.EmbedApplet(app_id, view token, controller) ──> camellia_app_host
                                                                                   │ Library: the applet's URL
                                                                                   │ Grants: panel.applet? and its app's grants
                                                                                   ▼
                                                        user layer's Realm.CreateChild(#applets, <app id>, dynamic offers)
                                                                                   │ ViewProvider.CreateView2(view token)
```

- **`Launcher.EmbedApplet`** (new; the app host). The panel makes a
  `ViewCreationTokenPair` and keeps the viewport half. It sends the view
  half with the app id and a server end of a new **`AppletController`**,
  whose channel is the applet's lifetime:
  - the panel closing it destroys the child;
  - the child stopping closes it, with an epitaph saying why.

  Errors: `NOT_LOGGED_IN`, `NOT_AN_APPLET` (unknown id, or no applet
  declared), `NOT_GRANTED` (no `panel.applet`), `FAILED`.
- **The app host** looks the app up in the Library (package URL plus the
  applet's component) and asks the store for its grants
  (`Grants.GrantedFor`). Without `panel.applet` it refuses. Otherwise it
  creates the child **`#applets:<app id>`** in the user layer (through
  its exposed `Realm`, as it already reaches `#elements`), with the app's
  other grants as dynamic offers (`grants.rs`, the same builder). It then
  opens its exposed `ViewProvider` and calls `CreateView2`.
- **`#applets`** (new collection in `camellia_user_session`):
  - `transient`, `persistent_storage`, the apps' environment (the
    upgradable resolver, P0);
  - `allowed_offers: static_and_dynamic`;
  - statically offered only the drawing set: Flatland, Allocator, sysmem,
    input3, `WindowSelf`, `camellia.settings.Theme`, fonts, the icons
    directory;
  - `data` storage, which the files service maps by app id: an applet
    shares its app's data folder (§9.2).
  - Not `fuchsia.element.Manager`'s, so the WM never presents an applet as
    a window.
- **Grants apply at the next start**, P7's rule: a permission changed in
  Settings > Apps takes effect when the applet next starts (the next
  login, or a relaunch).

## 4. The panel

- **Which applets.** The panel reads the Library (already offered to shell
  surfaces) for entries with an `applet`. Its layout is the account's
  `panel.applets`:
  - names are first-party catalogue names (F0) or **app ids of declared
    applets**;
  - every declared applet the setting does not mention goes at the **start
    of the right group, before the keyboard layout** (`Layout::leading`),
    which is "granting places it"; the bell always ends the bar (operator,
    2026-11-26, after F8 landed: originally the end of the `end` zone);
  - an app id that is not a declared applet is dropped and logged, as an
    unknown name is today;
  - a setting still never names a component (SEC1): an app id resolves to
    a URL only in the app host, through the Library.
- **Embedding.** A third-party slot embeds through `EmbedApplet` instead
  of `Realm.OpenController`. Everything after the view token is F0's path:
  the viewport, the slot, re-injected pointer events, the hosted-surface
  registration that anchors its popups.
- **Refused** (`NOT_GRANTED`, `NOT_AN_APPLET`, `NOT_LOGGED_IN`): the slot
  is removed, not left empty, and is not relaunched until the layout or
  the Library changes. Logged and in Inspect.
- **The present timeout** applies to every applet, first-party included:
  - a slot that has not presented content within **10 s** of embedding
    (generous: a libcosmic applet's first frame takes seconds on FEMU)
    (`ChildViewWatcher` never reports `CONTENT_HAS_PRESENTED`) is retired
    -- its controller dropped, the viewport released, the space closed --
    and counted as a failure;
  - F0's backoff (1 s, doubling to 30 s, then given up) relaunches it.
  A crash closes the controller and takes the same path.
- An applet that presented and then hangs keeps its last frame (its
  Flatland session is its own) and blocks nothing; its popups and clicks
  simply go unanswered.
- Inspect `root/applets/<name>` as F0's, plus `refused` (the reason) and
  `timed_out_total`.

## 5. The test fixture

`camellia_test_applet` (test-only, never in a release image, like
`camellia_shell_stub`):

- two app packages built from one binary;
- in the catalogue for eng builds, so the Store can install them.

| App id | Its applet |
|---|---|
| `org.camelliadesktop.test.Applet` | Draws a label; a click opens a popup; a right click **panics** (the crash). |
| `org.camelliadesktop.test.HangingApplet` | Never presents (its manifest sets a mode the binary reads from `program.environ`): the hang. |

Both declare `panel.applet` and nothing else.

## 6. Security

- Third-party code runs in the user layer, with what its app was granted
  and the drawing set -- nothing the system shell holds. The panel gains
  only the ability to ask the app host to embed an app's declared applet.
- `EmbedApplet` reaches the shell surfaces through the existing
  `Launcher` offer. It starts nothing but a declared, granted applet, and
  only into `#applets`.
- An applet's view is a child of the panel's view. It can draw only in its
  slot and receives only the pointer events the panel forwards (A8). It
  cannot read the panel's pixels or other applets' input.
- Consent is a P7 permission, shown at install, revocable in Settings.

## 7. Tests

- **Unit**:
  - `app.ron` validation (applet iff `panel.applet`, component, width);
  - the panel's layout with app ids (append, drop unknown, explicit
    placement);
  - the app host's request: refusals by case, the child name and offers;
  - the present timeout's state.
- **T3**:
  - `third_party_applet`: install the fixture from the Store (consent). The
    panel shows it (Inspect `applets/org.camelliadesktop.test.Applet/ready`)
    and its popup opens. A right click crashes it: the panel and the clock
    stay up, and it comes back after the backoff.
  - `hanging_applet`: install the hanging fixture. It times out, is
    retired and relaunched, and the panel stays up.
  - `applet_not_granted`: revoke `panel.applet` (store-ctl). After a
    relaunch the applet is refused and its slot is gone.
  - Teardown uninstalls the fixtures.

## 8. Decisions (operator, 2026-11-25)

1. Third-party applets run **in the user layer, started by the app host**;
   the panel embeds their views.
2. Consent is the **`panel.applet` permission**; **granting places it**,
   revoking removes it. Placement (2026-11-26): an unplaced applet comes
   first in the right group, then the keyboard layout, volume, network,
   battery, and the bell always last.
3. An applet uses **its app's grants** beyond the drawing set.
4. The acceptance uses a **test fixture package** with crash and hang
   modes, never in a release image.

## 9. Close-out (2026-11-26)

### 9.1 What landed

As designed:
- **`camellia_apps`**: `app.ron`'s `applet` (component, width 24..=240), held
  to the `panel.applet` permission both ways. The library entry carries
  `applet: (url, width)`, its URL the app's package with the applet's
  component.
- **`Launcher.EmbedApplet` and `AppletController`**. The app host's
  `applets.rs`:
  - `decide` (pure: declared and granted, or why not);
  - `start` creates `#applets:<id>` through the user layer's `Realm`, with
    the app's grants as dynamic offers, starts it and gives its view the
    panel's token;
  - `hold` keeps it running until either side goes.
- **`#applets`** in the user session, with the drawing set only.
- **The runtime**: `EmbedApplet` gains a source (static child, or app).
  An app's applet ends when its controller channel closes. **One
  deadline**, 10 s, covers both the applet's view appearing and its first
  frame, for every applet, first-party included.
- **The panel**:
  - reads the Library for declared applets and lays them out by app id,
    appending any not mentioned to the end zone;
  - a refused applet leaves no hole and is retried only when the applets
    change;
  - Inspect adds `refused` and `timed_out_total`;
  - app ids are interned as the catalogue's names (bounded by installed
    apps).
- **`camellia_test_applet`** (test only, repository-only): an applet that
  crashes on a right click, and one that never serves its view.
- **The harness**: `repository = true` scenarios and
  `golden_test.py --repository` / `run_all.py --only repository`.
  `golden/repository.py` sets up a throwaway test repository:
  - fresh keys in the build directory;
  - the fixtures and the catalogue published from this build;
  - served on :8084 and registered on the device under both of Camellia's
    names.

### 9.2 Found

1. **The present timeout first missed a hung applet**: the embedding task
   waited for the applet's `ViewRef` before starting the timer, and an
   applet that never serves its view never gives one. One deadline now
   covers both waits.
2. **An applet shares its app's data folder.** The files service names an
   app's storage folder by the app id inside `<collection>:<id>:0`,
   whatever the collection, so `#applets:<id>` and `#elements:<id>` meet in
   `apps/<id>`. Better than the design's separate folder (an app and its
   applet share settings), and uninstalling removes it with the app's. Two
   processes may write it at once; that is the app's business.
3. **`ffx repository server start --background` returns at once**, and a
   server that cannot bind (the old one still stopping) dies unreported.
   The harness waits for the old server to go and checks the new one is
   listed.
4. **Grants are checked at start, P7's rule**: revoking `panel.applet`
   takes effect at the applet's next start. `applet_not_granted` crashes
   it to get there.

### 9.3 Tests

- Unit:
  - `app.ron`'s applet rules and the entry's URL;
  - `panel.applet` as the one permission that grants nothing;
  - the app host's `decide`;
  - the panel's layout with app ids (append, explicit placement, unknown
    dropped, interning) and the Library's declared applets.
- T3, opt-in `--only repository`:
  - `third_party_applet`: install (consent), shown and up, its popup opens
    and closes; a right-click crash leaves the panel and the clock up, and
    the backoff brings it back.
  - `hanging_applet`: timed out, not ready; the clock and the bell stay up.
  - `applet_not_granted`: denied, then crashed; its relaunch is refused
    (`NotGranted`) and its slot is gone.

### 9.4 After landing: the bar's spacing and order (operator, 2026-11-26)

- **Closer, macOS-style.** Slots are sized to their content -- 28 px for a
  16-pixel icon, 32 for the battery glyph, 36 for the bell and its "9+"
  badge (was 48 each) -- with 4 px between items (was 8): about 16 px
  between icons (was about 40). Each applet's `APPLET_WIDTH` follows its
  slot, since its popup is anchored to it.
- **Order.** The right group is: installed applets no setting places
  (`Layout::leading`), the keyboard layout, then the end zone -- volume,
  network, battery -- and **the bell always last**, wherever `end` lists it
  (`applets::LAST`). An applet a setting places stays where it is put.

### 9.5 Remaining

- A Settings page to arrange and hide applets (the F0 follow-up).
- The fixtures leave with the release catalogue (P0d), with
  `camellia_shell_stub`.
