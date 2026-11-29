# camellia_store_app — the Store

`org.camelliadesktop.Store` (P5): browse the catalogue, install, open,
update and uninstall apps, and start the system update. A libcosmic app in
**base**. Design: `documentation/p5_store_app.md`; P6b, P7, P7c refined it.

## How it starts, and what it holds

The window manager launches it into its own collection, **`#store`**
(`WindowManager.OpenStore`, P7c), from the launcher and dock entry
(`camellia:store`) or the panel's system menu (**Application Store**).
`#store` is offered exactly what the Store uses:

- `camellia.apps.Catalog`: the catalogue, listings, icons;
- `camellia.apps.StoreInstaller`: install what the catalogue lists,
  uninstall, check for updates, start the **offered** system update. Never
  the URL-taking `Installer` (`store-ctl`'s);
- `camellia.apps.Launcher` (Open), and the usual window and theme protocols.

It holds none of Settings' protocols (`Apps`, `AppRestarter`, the settings
managers). `camellia_store/src/routing.rs` tests this.

## Pages

| Page | Shows |
|---|---|
| **Explore** | every app in the catalogue: icon, name, summary, and Install / Open / Update |
| **Installed** | what this account runs (the image's apps and its own) |
| **Updates** | apps with a strictly newer version, **Update all**, and the system update when the catalogue offers a newer release; opening it checks again |
| an app's page | "This app can" (its permissions, with its reasons), description, release notes, licence, rating, privacy, links; Uninstall (asks: keep or delete its files) or Remove update |

**Install is consent** (P7): Install on an Explore row first reads the
listing and, if the app asks for anything, shows "Install <app>? <app> will
be able to: ...". The decision can be changed later in Settings > Apps.

Offline, it shows the last good catalogue, with "Can't reach the Store"
and Try again (the golden `store_offline`).

## Source

| File | |
|---|---|
| `src/main.rs` | the libcosmic app: pages, app page, dialogs |
| `src/model.rs` | pure: each row's action and removal, the pages' lists, permission lines (unit-tested) |
| `src/client.rs` | the calls, on the runtime's worker (`winit_fuchsia_runtime::shell::call_on_worker`); errors in words |

To publish what it shows (new apps, versions, system images), see
`camellia_store/README.md`, "Publishing".
