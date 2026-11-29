# camellia_catalog — the catalogue package

`fuchsia-pkg://camelliadesktop.org/catalog` (P2): every app the repository
offers, at the exact version built, with its listing and icon. It is a
package in the same TUF repository as the apps, so it is signed and
verified like them; a tampered one is refused and the store keeps the last
good copy. In neither base nor cache: it lives only in the repository.
Design: `documentation/p2_catalogue.md`.

## What is in it

- `data/catalog.ron` (`camellia_apps::catalog::Catalog`): per app, its
  package name, its **pinned** URL (`...?hash=<meta.far>` of this build),
  the icon's path, screenshots (none yet) and its whole `app.ron` listing.
- `data/icons/<package>.svg`: each app's icon.

`make_catalog.py` writes `catalog.ron` at build time from each app's
`package_manifest.json` (its hash), `app.ron` and `icon.svg`. It refuses an
app whose package is not in Camellia's repository, and (P6b) an icon over
**64 KiB** or not an SVG document. The output is deterministic.

## Adding an app

Add it to `_apps` in `BUILD.gn` (its package target, package name and
directory). Every app the repository offers is listed, preinstalled or not:
the catalogue is how devices learn of a new version.

## Publishing

The catalogue names hashes from **one build**: publish it together with
the app packages of the same `fx build`. The whole procedure is in
`camellia_store/README.md`, "Publishing".

**Not yet:** the catalogue's optional `system` entry (the current system
release, which drives automatic system updates) has no input here; P0c's
release command adds it (`camellia_store/README.md` §4).
