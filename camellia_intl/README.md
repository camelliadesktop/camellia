# camellia_intl

The desktop's language, region and time zone, **live**, from
`fuchsia.intl.PropertyProvider`.

Most components never need it: the language is fixed when a component starts
([camellia_posix_locale](../camellia_posix_locale/README.md)), and the window
manager relaunches the shell on a change. It is for the few that must follow one
while they run.

- `watch_profile(on_profile)`: calls back with each profile until told to stop,
  reconnecting as needed. Do not write another `PropertyProvider` loop.
- `locales(profile)`, `bare_tag(locale)`: the languages in order, as plain tags.

Tests: `fx test camellia_intl_tests` (see `BUILD.gn`). Design:
[g8_n0_intl_design.md](../documentation/g8_n0_intl_design.md) §7.1.
