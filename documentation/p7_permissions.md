# P7 — Permissions and consent

Status: **done** (2026-11-22; close-out §9). Epic P. Inputs: P1 (each app declares
`permissions` with a reason), P3 (per-account installs), P5 (the Store),
U0 §7.4 (dynamic offers carry a directory, attenuated, into a collection
child), S0 §9 (the accepted exposure this ends).

Operator decisions (2026-11-22):
- **Mechanism: patch the platform `element_manager`**, small and generic,
  re-applied on upgrades; no fork. Camellia's logic stays in Camellia.
- **Consent at install, and in Settings**: the Store's Install shows what
  the app asks for and means Allow; the image's own apps keep what their
  image version declares; Settings > Apps grants and revokes. No dialog
  interrupts a launch.
- **One permission per folder**: `files.music`, `files.pictures`,
  `files.videos`, read-only.

## 1. Goals and non-goals

Goals:
- An app reads Music, Pictures or Videos **only if it was granted that
  folder**. Today every app in `#elements` reads all three (S0 §9).
- A grant is a **capability routed to one app instance** when it starts (a
  dynamic offer), so an app without one has no such folder in its
  namespace: no run-time check exists to get wrong.
- Consent and control: the Store shows an app's permissions before
  install; Settings > Apps lists the apps, their details and permissions,
  each a switch. A change applies the next time the app starts.
- An update that declares a **new** permission does not get it silently.

**Acceptance:** Play (declares `files.videos`, `files.music`) sees
`/media/Videos` and `/media/Music` and not `/media/Pictures`; Hello
(declares nothing) sees no `/media`; revoking Play's Videos in Settings
removes `/media/Videos` at its next start; installing an app from the
Store that declares `files.pictures` grants it; an app launched by
`ffx session add` gets no grant.

Non-goals (later): network, camera, microphone and write grants (§2, the
same mechanism); a launch-time prompt; restarting an app from Settings;
default apps by file type and uninstall in Settings > Apps (P7b);
`ffx session add` of an app id with its grants.

## 2. Which grants a desktop needs

Every grant is a directory or a protocol, so one mechanism serves all:
read Music/Pictures/Videos (**P7**); write them (a photo editor); network
(every app has it today; before third-party apps); camera and microphone
(with hardware); removable drives (with USB storage). Per-file access is
Open With and the file chooser (S2, S3); the clipboard is gated by focus
(B36); notifications stay allowed.

## 3. The platform patch (`element_manager`)

`third_party_patches/element-manager-dynamic-offers.patch`, about 40 lines
plus a test:

- `ProposeElement` reads one reserved annotation, key
  `{ namespace: "element_manager", value: "dynamic_offers" }`, whose value
  is a **buffer** holding a persisted `fuchsia.component.decl.Component`
  with only `offers` set. It is removed from the element's annotations (no
  one else ever sees it) and its offers are passed as
  `CreateChildArgs.dynamic_offers` when the child is created. A malformed
  value, or one on an element that asks to persist, is `INVALID_ARGS`.
- Nothing else changes; without the annotation the behaviour is upstream's.

It knows nothing of Camellia: any element manager client could use it. In
Camellia exactly one client exists, the app host (the user layer exposes
`fuchsia.element.Manager` to its parent alone, and only the app host opens
it). The collection `#elements` gets `allowed_offers:
"static_and_dynamic"`; its static media offers are removed.

## 4. Who decides: the store daemon

The store already owns what each account has installed and every pinned
app's metadata (P1, P3), so it owns grants too:

- Per account, `decisions: app id -> permission -> allow | deny`, in
  `/data/permissions.ron` (written atomically, as `installed.ron`).
- **Effective grants** of an app = the permissions **its pinned version
  declares** that are allowed, where an undecided permission is allowed
  only if **the image's version of that app declares it** (the image's own
  apps keep what they shipped with). Pure, in `permissions.rs`,
  unit-tested: an update declaring a new permission is undecided and not
  in the image, so denied until the user allows it.
- `InstallFromCatalog` records **allow** for every permission the
  installed version declares (the Store showed them; Install is consent).
  `store-ctl install` (the operator's) records nothing.
- Uninstall forgets the app's decisions.

Names are a closed set, `camellia_apps::permissions`, the single authoring
point: name, title, and what it grants (the `user_root` subdirectory and
the target name the app uses, `media_music` etc.). `app.ron` validation
refuses an unknown name.

## 5. Protocols (`camellia.apps`)

- **`Permissions`** (Settings and `store-ctl`): `List() -> vector<AppPermissions>`
  for the logged-in account (app id, name, and each declared permission:
  name, title, reason, granted); `Set(app_id, permission, granted) -> ()
  error PermissionError` (`NOT_LOGGED_IN`, `UNKNOWN_APP`,
  `NOT_DECLARED`).
- **`Grants`** (the app host alone): `GrantedFor(app_id) -> (vector<string>)`
  -- the effective grants, read at each launch.
- `StoreInstaller.InstallFromCatalog` records the consent (§4).

## 6. The app host builds the offers

At each launch (`propose`, the one path: launcher, dock, Open With), the
app host asks `Grants.GrantedFor(id)`, maps each name through
`camellia_apps::permissions` to a directory offer (source
`#camellia_files_service`'s `user_root`, `subdir` the folder, rights
`r*`, target name `media_<folder>`), and adds the annotation. A store that
cannot answer means **no grants** (fail closed), logged.
`ProposeElement` forwarded from outside (`ffx session add`) has any
`dynamic_offers` annotation **removed** before it reaches the element
manager.

Apps keep their `user_files.shard.cml` `use` of `media_*` (optional): with
a grant it is routed, without one the folder is absent.

## 7. The Store and Settings

- **Store**: an app page lists "This app can: Read your Pictures" (title
  and the app's reason) above Install; Install is the consent.
- **Settings > Apps** (new page, `camellia_settings_app`): the logged-in
  account's apps (icon, name, version, developer), and for each declared
  permission a switch with its reason; "Applies the next time <app>
  starts." Settings gets `camellia.apps.Permissions` in `#privileged`.

## 8. Tests

- Units: effective grants (`permissions.rs`: image default, install
  consent, revoke, a new permission in an update, uninstall forgets); the
  offer built for each name; the element_manager patch's annotation
  parsing (in the patch); the manifest test extended (Settings gets
  `Permissions`; only the app host gets `Grants`; `#elements` has no
  static media offer).
- T3: Play's namespace has `/media/Videos` and not `/media/Pictures`;
  Hello's has no `/media` (a new `sees` harness step, `ffx component
  explore`).
- FEMU: the acceptance (§1), revoke through Settings, consent through the
  Store with the test repository.

## 9. Close-out (2026-11-22)

Shipped as designed (§3-§8):
- **The patch** (`element-manager-dynamic-offers.patch`, 207 lines, most
  of them its three tests): `take_dynamic_offers` reads and removes the
  annotation; `launch_element_with_offers` creates the child with them;
  `launch_element` stays for upstream's tests. Its tests run from
  `//src/camellia:tests`; the README lists it with its re-apply step.
- `camellia_apps::permissions` (the three names, titles, folders; held to
  `user_files.shard.cml` by a test); `app.ron` refuses unknown names.
- The store: `permissions.rs` (effective grants, unit-tested), decisions in
  `/data/permissions.ron`, consent in `install_from_catalog`, forgetting in
  uninstall; the image's versions are read too, for their declarations;
  `Permissions` and `Grants`.
- The app host: `grants.rs` builds a read-only directory offer per grant
  from `#camellia_files_service`'s `user_root` and the annotation; a
  forwarded `ProposeElement` has it stripped.
- `#elements`: `allowed_offers: "static_and_dynamic"`, the static media
  offers gone. Play declares `files.videos` and `files.music`.
- The Store: "This app can" on an app page; Install from a row reads the
  listing first and asks ("Install Sample? Sample will be able to: ...")
  when the app declares anything.
- Settings > Apps: the apps that ask for access, a switch per permission
  with the app's reason.
- `store-ctl permissions | allow | deny`; the harness's `sees` step and
  the T3 `grants`; the routing test covers `Grants` (the app host alone),
  `Permissions` (Settings and store-ctl) and `#elements` (no static media).

On FEMU (§1's acceptance):
- Play, from the launcher, has `/media/Music` and `/media/Videos` and only
  a dangling `Pictures` entry (an optional use with no route: listed, not
  openable); Hello has three dangling entries. The file chooser already
  skips them (`is_dir` is false).
- `store-ctl deny ... files.videos`, then Play restarted: Videos gone.
  The same switch in Settings > Apps records the same decision.
- Play started by `ffx session add`: no grant (all three dangling).
- With the test repository and a temporary build of Sample declaring
  `files.pictures`: Install on its row showed the consent dialog; Install
  recorded the grant; Sample opened from the Store has `/media/Pictures`
  alone.

Notes:
- An app launched by `ffx session add` (the golden harness's `apps` and
  `launch`) now has no media folders, by design.
- Goldens: the file chooser's sidebar in `open_dialog_example` and
  `edit_open_dialog` now lists only the app's own folder (both apps are
  launched by `ffx session add` and declare no media), re-captured and
  reviewed. `edit_open_music` (S3.6: picking a file in Music from the Text
  Editor) is retired: the editor declares no media permission, so it no
  longer sees Music. Picking from a **granted** media folder has no
  end-to-end test until an app in the library both declares a folder and
  opens a dialog (P7b).
- A grant is fixed at start; Settings says so. Restarting an app from
  Settings, the full app list, default apps and uninstall there are P7b.

