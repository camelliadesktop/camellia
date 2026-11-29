# P7c — Fixes from the review of P5-P7b

Status: **done** (2026-11-22; close-out §9). Epic P. The operator's review of the Store,
updates and permissions asked for these before more delivery work; the
operator chose to **replace** `camellia.apps.Permissions` with
`camellia.apps.Apps` (nothing outside Camellia uses it).

## 1. One collection per privileged application

Offers to a collection reach every member: Settings and the Store shared
`#privileged`, so each could take the other's protocols; only each
manifest's `use` and a string test kept them apart. Now the window manager
has **`#settings`** and **`#store`**, each offered exactly what its
application uses:

| | `#settings` | `#store` |
|---|---|---|
| window surface, keys, runtime basics, theme, fonts, icons, app icons, Launcher, clipboard | yes | yes |
| settings and theme managers, `Config`, `LibraryManager`, `Library`, fonts manager, wallpapers, accounts | yes | |
| `camellia.apps.Apps`, `AppRestarter`, `AssociationsManager` | yes | |
| `StoreInstaller` | yes (uninstall) | yes |
| `Catalog` | | yes |

`privileged.rs` launches each into its own collection (monikers
`settings:settings`, `store:store`).

## 2. Permission decisions on the account's volume

`/data/permissions.ron` held every account's decisions on the system
volume, against U6 (an account's state lives on its encrypted volume) and
U8 (a logout leaves nothing of it). The decisions move to the account's
**`UserState.store`** (`state/system/store/permissions.ron`): the store
binds it at each account change (`camellia_session_client::bind_user_state`)
and reads the decisions then; with nobody logged in it holds none.
`installed.ron` stays machine-wide (boot pins the union of every account's
installs before anyone logs in). Inspect `account/decisions_bound` joins
`logout_audit`.

## 3. `camellia.apps.Apps` replaces `Permissions`

```
protocol Apps {
    List() -> (vector<AppInfo>) error AppsError;          // every app this account runs
    SetPermission(app_id, permission, granted) -> () error AppsError;
}
type AppInfo = table { app_id, name, version, developer, package,
                       removal AppRemoval, permissions vector<PermissionState> };
type AppsError = flexible enum { NOT_LOGGED_IN, UNKNOWN_APP, NOT_DECLARED, STORAGE };
```

`AppRestarter.Restart` answers `RestartError { NOT_LOGGED_IN, APP_BUSY,
FAILED }`; `LaunchError` loses `APP_BUSY` (only a restart can be declined).

## 4. The element_manager patch refuses an oversized annotation

The dynamic-offers annotation may hold at most 64 KiB (`INVALID_ARGS`
otherwise); tested in the patch.

## 5. Routing tests read manifests, not strings

A `cml` test helper parses the manifests with `serde_json5` and answers
"which offers name this capability, from where, to whom" (`camellia_cml`,
test-only): the routing tests are rewritten on it. (The privileged apps'
uses are direct, so shard includes are not followed.)

## 6. The store daemon, split by responsibility

`main.rs` keeps boot and serving; `installer.rs` (install, uninstall,
pins), `catalog_service.rs` (`Catalog`), `check.rs` (the update timer and
check), `apps_service.rs` (`Apps`, `Grants`, decisions). The pure modules
stay as they are.

## 7. Smaller

- `winit_fuchsia_runtime::shell::call` -- run a FIDL call on the worker and
  deliver its answer as a message -- replaces the copies in the Store and
  Settings.
- A `camellia_apps` test holds every bundled app to its permissions: an
  app that declares `files.<folder>.write` includes
  `media_write.shard.cml`, one that does not, does not.
- Consent at install records the permissions of the version actually
  installed (its own `app.ron`), not the catalogue's listing read after.

## 8. Tests

Units for each item; the full suite; FEMU: Settings and the Store open and
work from their own collections, `ffx component doctor` shows each with
only its protocols; a decision survives logout/login and is absent while
logged out (`logout_audit`).

## 9. Close-out (2026-11-22)

Shipped as designed (§1-§7):
- **Collections**: `#settings` and `#store` in `camellia_wm.cml`;
  `privileged.rs` takes the collection per launch. `ffx component doctor`
  on FEMU: `settings:settings` has `Apps`, `AppRestarter`,
  `StoreInstaller`, `AssociationsManager`, `Config`, `ConfigManager`,
  `Library`; `store:store` has `Catalog`, `Launcher`, `StoreInstaller`.
  The routing test checks the offers per collection (the Store is offered
  none of Settings' protocols, Settings not the catalogue).
- **Decisions on the account's volume**: `UserState.store` joins
  `volume.rs::SYSTEM_STATE` (the accounts routing test covers its four
  places); the store binds `/user_state` at each account change
  (`apps_service.rs::load_decisions`). On FEMU: a denial survived logout
  and login; while logged out `account/decisions_bound` is 0 and `Apps`
  answers `NOT_LOGGED_IN`. `logout_audit` checks the gauge.
- **`Apps`** replaces `Permissions` (`AppInfo`, `AppsError`,
  `SetPermission`); `RestartError`; `LaunchError` lost `APP_BUSY`.
- **Patch**: annotations over 64 KiB refused before allocating, tested.
- **`camellia_cml`** (test-only): manifests parsed with `serde_json5`;
  `camellia_store/src/routing.rs` asks exact questions ("the session
  routes `Grants` to `#camellia_app_host` and nothing else").
- **Store daemon**: `main.rs` 1,392 lines -> 674 (boot, packaged apps,
  account, serving); `installer.rs`, `catalog_service.rs`, `check.rs`,
  `apps_service.rs`, `routing.rs`. Moved as whole methods; the child
  modules see the root's private fields.
- **Smaller**: `winit_fuchsia_runtime::shell::call_on_worker` replaces the
  Store's and Settings' hand-wired oneshots; `camellia_apps` holds every
  bundled app's media shard to its `.write` declarations; consent records
  the installed version's own permissions
  (`install_returning_metadata`).

Follow-up (same day): `camellia_accounts`' routing test (the `UserState`
names) moved onto `camellia_cml` too; no routing test matches strings any
more. Checked by mutation: dropping `weak` from the store's `UserState`
offer fails it ("offers from the daemon are weak").

