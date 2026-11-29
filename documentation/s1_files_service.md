# S1 — `camellia_files_service`, folders and routes

Status: **done** (2026-10-31). Epic S, ROADMAP_WM.md. Design:
`s0_files_design.md` §4.1-4.2 (layout, what an app sees). Depends on P1a
step 1 (an element's name is its app id, so its folders are the same on
every launch).

## 1. Goals and non-goals

Goals:
- A static session child, `camellia_files_service`, that holds the user
  root and exposes it as the directory `user_root`.
- The layout on first start: `apps/`, `files/{Music,Pictures,Videos,AppData}/`,
  `state/`. A standard folder the user deleted is not recreated.
- The session routes, all static, to `#elements`:
  - `data` storage backed by `user_root/apps` (the hidden folder, `/data`);
  - `documents` storage backed by `user_root/files/AppData` (the visible
    folder, `/documents`);
  - `media_music`, `media_pictures`, `media_videos`: `user_root/files/<Folder>`
    read-only.
- A shard apps include to use them: `/documents` and `/media/{Music,Pictures,Videos}`.

Non-goals: Open With and saving (S2), the in-app dialog (B35), the Files app
(S5), accounts (the user root moves to the user volume in U2/U4).

## 2. Layout

The user root is `/data/users/default/` in the service's own `data`
storage until U2:

```
apps/                    storage `data` for #elements (hidden)
files/
  Music/ Pictures/ Videos/   read-only to apps
  AppData/               storage `documents` for #elements (visible)
state/
  files.ron              which standard folders the service has created
```

`state/files.ron` records each standard folder the service created. On start
it creates only folders not yet recorded, so a folder the user deleted stays
deleted. The record is written to a temporary file and renamed into place.
`apps/`, `files/`, `files/AppData/` and `state/` are always ensured, because
routes depend on them.

## 3. Routes (camellia_session)

```
capabilities:
  storage user_app_data  from #camellia_files_service, backing_dir user_root, subdir apps
  storage user_documents from #camellia_files_service, backing_dir user_root, subdir files/AppData
offer to #elements:
  storage user_app_data  as data
  storage user_documents as documents
  directory user_root subdir files/Music|Pictures|Videos, r*, as media_music|_pictures|_videos
offer storage data from parent to #camellia_files_service
```

`#elements` no longer gets the session's own `data` storage. Today no
element uses `/data`, so nothing moves.

The service is a subpackage of `camellia_session`, so it needs no base
package entry. S1 also moved the base package list from `//local/BUILD.gn`
to `//src/camellia/base_packages.gni` (assembly overrides must live under
`//local`, which imports the list), so adding a package touches only
Camellia's tree.

## 4. The app shard

`camellia_files_service/meta/user_files.shard.cml`: an app includes it to
use `documents` at `/documents` and the three media folders at
`/media/<Folder>` (`r*`). The library apps include it.

`documents` is a **required** use; the media directories are optional. An
optional *storage* use is not served in the session (§8). Required costs
nothing, since every app runs in camellia_session, which always offers
`documents`. Outside it the app still starts; only opening `/documents`
fails, with a routing error.

## 5. Tests

Hermetic (`camellia_files_service_tests`, RealmBuilder-free, like U0's
`cf_probe`): the test root wires the real `camellia_files_service` exactly as
the session does and starts two probe apps in an `elements` collection:

- the layout exists, with the record;
- app A writes `/data` and `/documents`; app B cannot see A's files in
  either, and writes its own;
- writing to `/media/Music` is refused; reading it works;
- A relaunched (destroyed and recreated under the same name) finds its
  files;
- a deleted standard folder is not recreated on the next start.

Unit tests: the layout and record logic on a temporary directory.

## 6. Security

Isolation is CF storage: each app's two folders are keyed by its moniker,
and no app is offered `user_root` itself. Media is `r*`. `user_root` is
exposed to the session only, which routes the narrowed pieces.

## 7. Performance

None: one directory open per route, no service in the I/O path (the
service forwards `user_root` as a remote directory).

## 8. Results (2026-10-31, FEMU)

- `camellia_files_service_unittests`: six layout cases (first start,
  second start, a deleted standard folder stays deleted, structural
  directories restored, damaged record, existing files kept).
- `camellia_files_service_tests` (hermetic): app B sees none of app A's
  files in either folder; `/media/Music` lists the planted file and refuses
  writes (`PermissionDenied`); no app sees the user root; A relaunched under
  the same name finds both its files.
- `run_all.py`: build check, 33/33 unit and e2e packages, 33 golden
  scenarios. The library apps now start with the shard and draw as before.
- In the real session: Hello launched with its app id; from its namespace
  `/media` holds Music, Pictures and Videos, a write to `/media/Music` is
  refused, and a file written to `/documents` lands at
  `files/AppData/elements:org.camelliadesktop.CosmicHello:0/data/hello.txt`
  under the service's user root. The service started on that first open and
  logged `created Music, Pictures, Videos`; the record reads
  `(created:["Music","Pictures","Videos"])`.

**Finding: an optional storage use is not served in the session.** With
`documents` optional in the shard, component_manager logged at launch
"Optional storage `documents` was not available ... availability requested
by the target has stronger guarantees than what is being provided at the
source", although `ffx component route` reported the route a success. An
open of `/documents` then **hung** rather than failing, and wedged
`ffx component list` and `explore` until the emulator restarted. The same
message appears for platform components with an optional `data` use
(`timekeeper`, `element_manager`, the font server), while the WM's required
`data` works. Made required, the same steps work. The hermetic test did not
show it (the optional use was served there), so only a device run catches it.
