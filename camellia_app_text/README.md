# camellia_app_text

What the Store and Settings > Apps both say about an app, in the reader's
language: today, the title of each permission (`permission_title`).

The permissions themselves, with their English titles, are in
`camellia_apps/src/permissions.rs`. A new one needs its title here too; the
crate's test fails until it has one. Catalogues: `camellia_l10n/README.md`.
