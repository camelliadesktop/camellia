# camellia_posix_locale

Fuchsia's language, region and time zone as the environment a ported Linux app
reads: `LANGUAGE`, `LC_*`, `TZ`, `TZDIR`. The client runtimes link it, so an app
and its crates need no change.

It reads `fuchsia.intl.PropertyProvider` once, before `main`, waiting at most
250 ms. The language is therefore fixed for the life of the process. A variable
the manifest sets is left alone; with no profile the app runs in English and UTC.

The app's manifest includes `winit_fuchsia_runtime/meta/intl.shard.cml`, which
also routes the time-zone files
([camellia_zoneinfo](../camellia_zoneinfo/README.md)).

`tests/environment.rs` is a binary of its own, linked as an app is, because
whether the constructor runs at all depends on the linker. Design:
[g8_n0_intl_design.md](../documentation/g8_n0_intl_design.md) §6.
