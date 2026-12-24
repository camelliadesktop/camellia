# New Window — a second instance of an app

Status: complete.

Files' New Window and Open in New Window, and the Text Editor's New Window,
start another copy of the executable upstream. Camellia's do the same through
the app host. **One instance stays the default**: the dock, the launcher and
Open With go to the running app; only an explicit New Window starts another.

## 1. A second instance is `<app id>.<n>`

An element's name is its app id: its storage, its grants, its place in the
dock and in the System Monitor all come from it. The second instance of
`org.camelliadesktop.Files` is named `org.camelliadesktop.Files.2`, in the same
collection as the first.

The name is unambiguous because **an app id may not end in `.<number>`**, a new
rule in `camellia_apps::is_app_id` that no existing id breaks. Two functions
beside it are the only code that knows the form: `instance_name(id, n)` and
`app_of(name)`, which gives the app id of any element name.

This replaces the plan's separate collection, which would have needed every
offer of `#elements` and of `#files_app` a second time, and a new rule in
`element_manager`. Here both collections, their offers and the routing by URL
apply as they are.

## 2. Asking

| Step | Call |
|---|---|
| The app asks for another of itself | `WindowSelf.NewWindow(view_ref, place)` |
| The window manager knows the view's app | `Launcher.LaunchAnother(app_id, place)` |
| The app host takes the lowest free number from 2 to 9 and proposes it, with the app's grants as they are now | `element_manager` |
| It hands the new instance `place`, if any | `DocumentHandler.OpenPlace(place)` |

`Launcher` stays privileged: an app can only ask through its own view, so only
for itself. At nine instances the request is refused, and logged. The window
manager has one request per app under way and drops the rest, and the app host
starts one instance of an app at a time but never makes one app wait for
another; so an app that asks in a loop delays nobody, and no Force Quit.

While an app is being stopped (Quit, Force Quit, restart) it gets no new
instance: one would outlive the Quit, or be brought forward in place of the
restart.

`place` is text the app wrote for itself, such as the folder Files has open. It
is read by the same app with the same access, so it grants nothing.

## 3. Everything that acts on an app acts on all of its instances

| What | How |
|---|---|
| One dock icon, the dock's focus, Close all | the window manager's `extract_app_id` uses `app_of` |
| Storage: both folders | `app_folders.rs` uses `app_of`, so both open the same ones; it checks the id that gives, which names the folder (`...2` is an instance of `..`) |
| CPU and memory per app | `classify` uses `app_of` |
| Quit, Force Quit, uninstall, restart after a permission change | the app host stops every instance; `restart` starts one |
| Open With | the documents go to the first instance, and that one comes forward |
| A launch while only `.2` is left | the app is running: it comes forward |
| Relaunch after the window manager restarts (H7) | one instance, as each app is launched once by id |
| Logout | the user layer goes with everything in it |
| Saved position | by the component's URL, shared; a second window is placed by the usual cascade |

Two instances share `/data`, as two processes do upstream: cosmic-config writes
each key atomically and each instance watches for the other's changes. An app
that cannot share its data does not call `NewWindow`.

An app whose security policy names its component (the browser's executable
memory) cannot have a second instance, and has no need: its windows are its
own process's.

## 4. Acceptance

- Unit tests: the names; the storage mapping; the monitor's classes; which
  number is taken next. `camellia_app_host_tests`: two requests at once, a
  launch while only another instance is left, Quit ending all.
- T3 `new_window`: New Window in Files opens at the same folder, under one dock
  icon (with a running dot per window); `new_window_one_app`: close one, the
  dock focuses the other; Quit closes both.
- T3 `edit_new_window`: the Text Editor's opens a second, empty editor.

The scenario also found that a client exiting during its closing fade left the
window manager's transition active until some later frame (`remove_tile`).
