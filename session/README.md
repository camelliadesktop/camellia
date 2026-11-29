# session

The two session manifests, which define Camellia's component topology and
all of its capability routing, plus one platform configuration file.

| File | What |
|---|---|
| `meta/camellia_session.cml` | **`camellia_session`**, the system layer: the session the device boots (set by `//local:camellia_standalone`). Its static children are the window manager, settings, notifications, the clipboard, fonts, icons, wallpapers, the media player, accounts, the app host, the store, the supervisor, a development probe for the privileged `camellia.window` (`camellia_shell_probe`), and the operators' `*_ctl` tools. |
| `meta/camellia_user_session.cml` | **`camellia_user_session`**, the user layer: created as `user:session` at login and destroyed at logout. It holds `element_manager` and the app collections (`#elements`, `#files_app`, `#applets`), the files service, the file chooser and `files-ctl`, all backed by the logged-in user's volume. |
| `config/setui_interfaces.json` | setui's interface list: the platform's defaults plus `Audio`, so setui owns the system volume. Read by the assembly override. |
| `BUILD.gn` | The two packages; the user session is a subpackage of the system one. |

## Rules these manifests follow

- **Privilege is routing.** A privileged protocol is routed only to the
  component that needs it; ordinary apps never see it.
- **Nothing other components must reach lives in a dynamic collection**,
  because a protocol cannot be routed out of one. That is why the
  notifications store, the clipboard and the fonts are static children.
- **`element_manager`'s configuration** (the Files app's URL goes to
  `#files_app`, everything else to `#elements`) is declared here as
  configuration capabilities and offered to it.
- **App permissions are not static routes:** the app host adds them at
  launch as dynamic offers, so `#elements` allows dynamic offers.
- **A session child with a bare URL is a subpackage**: add it to
  `BUILD.gn`'s `subpackages` as well as to the manifest's `children`.

Routing tests in the accounts daemon, the store and the panel read these
manifests (through `testing/camellia_cml`, a parser, not string matching)
and hold them to the rules.

## Design

[SHELL_ARCHITECTURE.md](../SHELL_ARCHITECTURE.md) §2 (the topology), and
[documentation/u4_user_layer.md](../documentation/u4_user_layer.md) (the
user layer).
