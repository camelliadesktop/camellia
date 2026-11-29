# camellia_about

The **About Camellia** dialog: displays the Camellia logo, short project
overview, Camellia build date (stamped at build time via `gen_build_date.py`),
and live Fuchsia platform / version / build date queried from
`fuchsia.buildinfo.Provider`.

Open it from the panel's system menu (**About Camellia**). The window manager
launches it on demand into its `#about` collection (`WindowManager.OpenAbout`)
and raises the existing window if it is already open.

## Tests

```sh
fx test camellia_about_tests
```
