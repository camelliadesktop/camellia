# camellia_files_service

The logged-in user's files. It holds the root of the user's encrypted
volume (`user_root`, from the accounts daemon) and is the one component in
the user layer that shares it out, so every app sees exactly the folders
routed or handed to it. It lives in the user layer, so it exists only while
someone is logged in.

## What it does

- **Lays out the volume.** It creates what the session's routes need
  before they can resolve, and the standard folders under `files/` (Music,
  Pictures, Videos) once each, so a folder the user deletes stays deleted.
- **Serves the folders other components are routed:**
  - `app_data` and `app_documents`, the backing of each app's two storage
    capabilities: a hidden `/data`, and a visible `/documents` shown in Files
    under Application Data. Each app's folder is named by its app id, so every
    instance of an app (New Window) has the same one.
  - `user_root` itself, for the Files app alone.
  - the read-only media folders, which an app gets only by a permission.
- **Open With** (`camellia.files.OpenWith`, privileged: Files and
  `files-ctl`). It hands one file to one app as a document (a one-entry
  directory the app can read and save in place) and launches the app
  through the app host.
- **Trash** (`camellia.files.Trash`, Files alone). The Trash lives on the
  user's volume beside `files/`, never inside it. Files sees its items
  read-only as the `trash` directory.
- **An uninstalled app's folders** (`camellia.files.AppStorage`, the
  store). The hidden folder is removed. The visible one is kept (moved to
  `AppData/Uninstalled/<name>`) or deleted, as the user chose.

## Manifest shards for apps

`meta/` also holds the shards an app includes to use the user's files:

| Shard | Gives the app |
|---|---|
| `user_files.shard.cml` | its own `documents`, the file chooser, the clipboard, and the read-only media folders (present only with the matching permission) |
| `media_write.shard.cml` | the media folders writable, again only with the permission |
| `document_handler.shard.cml` | Open With: it serves `camellia.files.DocumentHandler` |

## Tests

- `fx test camellia_files_service_unittests`.
- `fx test camellia_files_service_tests`: hermetic tests with a probe app
  checking what each kind of app can and cannot reach.
- The golden scenarios `files_app`, `open_with`, `files_trash` and
  `files_recents`, among others, on the device.

## Design

[documentation/s1_files_service.md](../documentation/s1_files_service.md),
[s2_open_with.md](../documentation/s2_open_with.md),
[s3_file_chooser.md](../documentation/s3_file_chooser.md) (§4.10: the app
folders), [s6_trash_recents_dnd.md](../documentation/s6_trash_recents_dnd.md),
and [p3_store_per_account.md](../documentation/p3_store_per_account.md)
(uninstalling).
