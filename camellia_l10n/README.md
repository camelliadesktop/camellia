# camellia_l10n

Camellia's own strings, translated with [Fluent](https://projectfluent.org)
as a ported COSMIC app's are. Design:
[g8_n0_intl_design.md](../documentation/g8_n0_intl_design.md) §7.

## Translating a component

1. Add `i18n/en/<crate>.ftl` (the source text, and the fallback) and
   `i18n/<language>/<crate>.ftl` beside its `src/`, for the ten languages
   Camellia is translated into: `de el es fr it nl pl pt ro sv`.
2. Copy `i18n.toml` and `Cargo.toml` from this folder. The macros read both
   when the crate is compiled; `Cargo.toml` is only a comment, because
   Camellia is not a Cargo project.
3. In `BUILD.gn`, add the dependency, both files and every `.ftl` as
   `inputs`, and the two variables the macros expect:

   ```gn
   inputs = [
     "Cargo.toml",
     "i18n.toml",
     "i18n/el/my_app.ftl",
     "i18n/en/my_app.ftl",
   ]
   rustenv = [
     "CARGO_MANIFEST_DIR=" + rebase_path(".", root_build_dir),
     "CARGO_PKG_NAME=my_app",
   ]
   ```

4. In the code, `camellia_l10n::catalogue!();` once at the crate root, then
   `fl!("id")` or `fl!("id", name = value)` (`use camellia_l10n::fl;`). An
   unknown id or argument does not compile.

The language is the one the process started in. Only a service that outlives a
language change and makes text a user sees spawns `CATALOGUE.follow(..)`.

Fluent wraps each argument in two invisible marks, so that a number stays
readable in Arabic or Hebrew. Tests compare `camellia_l10n::plain(&text)`.

## Dates, times and numbers

`camellia_l10n::format` writes them all, in the first language's formats;
nothing else in Camellia spells a month or a decimal point.

- `format::current()` for dates and times (`time`, `weekday_day_month`,
  `moment`, ...); `format::bytes`, `percent`, `per_second`, `figure` for
  figures.
- What writes a time while it runs also polls `format::follow(on_change)`, or
  it keeps the zone it started in. What shows the time now polls
  `format::follow_time(on_change)`: each minute and each clock correction too. `CATALOGUE.follow(..)` includes it.
- Logs and Inspect stay in plain English figures.

## Tone

Spanish addresses the reader as *tú* ("Escribe para ver más"), as GNOME and
COSMIC do, never *usted*.

## The font sample

`font-sample` (Settings > Fonts) is not a translation: each language has its own
sentence, from Pango's `pango-language-sample-table.h`, the one Linux font
pickers show. A new language takes its sentence from there.

## Checking

`python3 src/camellia/tools/check_catalogues.py` (part of `run_all.py`'s host
stage) fails on a catalogue that does not parse, a translation with an id or an
argument the English lacks, or a file missing from `BUILD.gn`, and reports how
much of each language is translated. This folder's own catalogue is
`format`'s (and one string for the crate's test).
