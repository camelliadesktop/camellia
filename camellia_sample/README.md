# camellia_sample — "Sample", the repository-only app

`org.camelliadesktop.Sample` (P3): the Counter's component under its own id,
listing and icon, offered by the catalogue and in **neither base nor
cache**, so the only way to get it is to install it from the Store (or
`store-ctl install camellia_sample`). It exists to exercise delivery end to
end: install, open, update, uninstall (keeping or deleting files), consent.

- `app.ron`: its listing (version `0.1.0`); `icon.svg`: its icon.
- `BUILD.gn`: `camellia_app_package("camellia_sample")` around
  `hello_world_app`'s component.

To try an update, bump `version` in `app.ron`, build, and publish it with the
catalogue (`camellia_store/README.md` §2); to try consent, give it a
permission (`camellia_apps/README.md`). Revert before committing: the
checked-in Sample is `0.1.0` with no permissions.
