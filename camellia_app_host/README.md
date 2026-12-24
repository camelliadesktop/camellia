# camellia_app_host

The one launch path for applications (P1a), and the system layer's door
into the logged-in user's layer (U4). A static child of `camellia_session`.

## What it serves

| Protocol | Holders | |
|---|---|---|
| `camellia.apps.Launcher` | the WM (shell), the user layer (files service), the supervisor | `Launch(app_id)`, `Open(app_id, documents)`: start an app by id, or bring a running one forward through the WM's `AppActivator`; `LaunchAnother(app_id, place)`: another instance, the element `<app id>.<n>` ([new_window.md](../documentation/new_window.md)) |
| `fuchsia.element.Manager` | the session (`ffx session add`) | forwarded to the logged-in user's `element_manager` |
| `camellia.apps.AppRemover` | the store | uninstall's clean-up: ask the app to close, stop it, remove its folders (P3b) |
| `camellia.apps.AppRestarter` | Settings | restart a running app after a permission change (P7b) |
| `camellia.apps.AppControl` | the System Monitor | `Quit(app_id)` (ask to close, as the title bar does; may be declined) and `ForceQuit(app_id)` (end it now), M1 |

## Launching, and grants (P7)

A launch looks the id up in the library, then proposes the element to the
user layer's `element_manager`, named by the app id (its storage key). It
asks the store's `camellia.apps.Grants` what the app is granted for the
logged-in account and attaches those capabilities as **dynamic offers**
(`src/grants.rs`): a media folder (read-only, or read-write for
`files.<folder>.write`) from the files service, or the network
(`network`) from the user layer's parent. They travel in the reserved
annotation `element_manager/dynamic_offers`, which Camellia's patch to the
platform `element_manager` turns into `CreateChildArgs.dynamic_offers`
(`third_party_patches/element-manager-dynamic-offers.patch`).

- No answer from the store means **no grants** (fail closed).
- A proposal **forwarded** from outside (`ffx session add`) has any grants
  annotation removed: only the app host grants. Apps started that way get
  no media folders and no network.
- Grants are fixed when the app starts; `AppRestarter.Restart` asks a
  running app to close (it may decline: unsaved work) and starts it again.

## Source

| File | |
|---|---|
| `src/main.rs` | the protocols, launching, and ending an app (`stop_app`: `ask_to_close`, then `end_app`) for uninstall, restart, Quit and Force Quit |
| `src/grants.rs` | the offers for a set of grants, the annotation, stripping (unit-tested) |
| `src/coalesce.rs` | one launch per app id within a short window |
| `tests/` | the hermetic test (`app_host_test`) |

## F8: applets

`Launcher.EmbedApplet(app_id, view_creation_token, applet)` starts the
applet an app declares (`app.ron`'s `applet`) for the panel:

- refused without the `panel.applet` permission (`NOT_GRANTED`), for an id
  with no declared applet (`NOT_AN_APPLET`), or with nobody logged in;
- otherwise created as `#applets:<app id>` through the user layer's `Realm`,
  with the app's grants as dynamic offers, and its view given the panel's
  token;
- the `AppletController` channel is its lifetime: the panel closing it
  destroys the child, and the child stopping closes it.

`src/applets.rs`; `documentation/f8_third_party_applets.md`.
