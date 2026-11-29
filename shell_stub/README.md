# camellia_shell_stub

A test fixture: the smallest possible shell surface. It serves
`fuchsia.ui.app.ViewProvider`, answers `CreateView2`, and fills its view with
one solid colour at whatever size the window manager gives it.

It shows that a shell surface needs no special client contract (the same
bootstrap every Camellia app runs) and that its size is the window
manager's to decide. The real shell (panel, dock, launcher) is libcosmic
apps; this stub exists for the tests.

## Variants

One binary, four manifests, each a shell-surface case for the scenarios:

| Manifest | Exercises |
|---|---|
| `camellia_shell_stub.cml` | a plain anchored surface and its strut |
| `camellia_shell_stub_osd.cml` | an overlay that lets the pointer through (`shell_overlay_through`) |
| `camellia_shell_stub_greedy.cml` | asking for properties beyond its grants, which is refused (`shell_not_granted`) |
| `camellia_shell_stub_typing.cml` | taking the keyboard on demand and counting the keys it gets (`shell_on_demand`) |

The scenarios launch it by URL
(`fuchsia-pkg://fuchsia.com/camellia_shell_stub#meta/<manifest>.cm`), so its
package is in `base_packages.gni`.

## Tests

`fx test camellia_shell_stub_tests`, and the scenarios above.

## Design

[documentation/e1_shell_surface_embedding.md](../documentation/e1_shell_surface_embedding.md)
§7.7, and
[documentation/e6_shell_surface_properties.md](../documentation/e6_shell_surface_properties.md)
for the property cases.
