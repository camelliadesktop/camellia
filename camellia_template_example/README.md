# camellia_template_example

Template Example (`org.camelliadesktop.test.Template`): An application for Camellia

Made by `tools/new_app.py` from
[Camellia's templates](../templates/README.md).

- `src/app.rs`: the application. `src/main.rs` starts it; `src/config.rs` is its
  settings; `src/i18n.rs` and `i18n/` are its text, in eleven languages.
- `app.ron`: what the launcher and the Store show, and what it may ask for.
- `meta/`: its manifests. An app gets only what is listed there.
- `applet/main.rs`: its panel applet, a component of its own.

Build it with the rest of Camellia (`fx build`), once it is in
`camellia_catalog/BUILD.gn`.
