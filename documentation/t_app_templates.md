# T-APP — Templates for new apps and applets

Status: complete.

Start a Camellia app as a COSMIC one is started, from pop-os's own template,
with nothing to edit before it builds, runs, is translated and follows the
theme.

    python3 src/camellia/tools/new_app.py org.camelliadesktop.Weather "Weather" --applet

## 1. What a new app is made of

| From | Files | How |
|---|---|---|
| `cosmic-app-template`, a submodule at a pinned commit, never edited | `src/app.rs`, `src/config.rs`, `src/i18n.rs`, the English strings | copied, with the few changes in `new_app.py`'s `EDITS` |
| `templates/app/` | `src/main.rs` (the runtime start), the manifest, `app.ron`, `icon.svg`, `BUILD.gn`, `README.md`, the strings in the ten other languages | copied |
| `templates/applet/` (`--applet`) | `applet/main.rs` and its manifest | copied; from `camellia_test_applet` (F8) |
| `templates/cosmic_app.gni` | the GN template every such app uses | imported, so a build fix reaches them all |

The changes to upstream are text replacements, each of which must match exactly
once. A patch file would apply with fuzz or fail with a reject; a replacement
that no longer matches names the text that moved. There are four kinds: the
app id and icon path, the names `cargo generate` would fill in, the
menu's width, and `open::that_detached`, since an app has no way to open a link
yet (it is logged).

Left out: `build.rs` and `xdgen` (`app.ron` replaces the desktop files), the
`justfile`, and Cargo's features. `single-instance` is what the app host does
(P1a), and `xdg-portal` is the system file chooser.

## 2. The applet is Camellia's own

Upstream's applet template needs libcosmic's `applet` feature, which needs
Wayland and the GPL cosmic-panel repository. Ours is one file: the
app's icon, a popup, the app's own strings. It holds the drawing capabilities only, and its
app asks for `panel.applet` (F8).

## 3. The example is the test

`camellia_template_example` is the generator's output, checked in.

- `tools/test_new_app.py` (host stage) generates it again and compares, so a
  template, a pin or the example cannot change alone.
- It is built with everything else and is in the catalogue only, never in the
  image, like `camellia_test_applet`.
- T3 `new_app` installs it, opens it, and checks its applet.

Generating the example during the build instead would need every packaging
template to take generated inputs, for a folder nobody could read.

## 4. Licence

Neither upstream repository has a licence file; whoever generates a project
names its licence. The submodule stays unmodified and is credited in `NOTICE`;
Camellia's files carry its header, and `--license` names the new app's in
`app.ron` and its About page. Upstream's three source files keep their own
`SPDX-License-Identifier` line, filled in with it.

## 5. Moving the pin

The template follows libcosmic's newest version, so its pin follows ours: the
last template commit that builds with the libcosmic in the tree, now `b0c5984`
(the next one is for the context drawer's new API).

    git -C third_party_patches/submodules/cosmic_app_template checkout <commit>
    rm -r camellia_template_example
    python3 tools/test_new_app.py --remake

and read the example's diff.
