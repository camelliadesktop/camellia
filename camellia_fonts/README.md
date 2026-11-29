# camellia_fonts

The shared font client (ROADMAP K2, K4b): a Rust library that gets every
Camellia process its typefaces from `camellia_font_server`, so no Camellia
binary has to embed the multi-megabyte CJK and emoji faces. Used by
`winit_fuchsia_runtime` (every libcosmic app), `iced_fuchsia` and
`camellia_wm`.

## The library (K4b, the default)

`connect_library()` lists **every** face the server has
(`fuchsia.fonts.experimental.Provider.ListTypefaces`) and fetches one VMO
handle per file, all at bootstrap and pipelined. `install(db, &library)` then
registers every face with a `fontdb` through `push_face_info`, parsing
nothing. Each file is a `LazyFont` that maps the handle the first time
cosmic-text reads it. Nothing is copied, and the handle duplicates the
server's one VMO rather than creating another.

- **cosmic-text name aliases.** `install` adds the names cosmic-text's
  fallback list asks for ("Noto Sans Thai" for "Noto Sans Thai UI", and so on).
- **PostScript names are synthesised**, keeping emoji detectable.
- **Inspect.** `record_inspect` publishes `root/fonts`: `source`, `files`,
  `faces`, and a live `files_mapped`.

This path links cosmic-text, for `fontdb`, and never a widget toolkit, so the
window manager still uses it as before. Design:
`documentation/k4b_lazy_font_library.md`.

The fixed plan below is the fallback when the experimental protocol is not
routed.

## What it fetches

A `FontPlan` is plain data: a list of families, each asked for by name with a
generic fallback, or by a code-point probe.

| Plan | Families |
|---|---|
| `FontPlan::v1()` (applications) | Roboto, Roboto Bold, Roboto Mono, CJK (probe U+4E2D), emoji (probe U+1F600) |
| `FontPlan::chrome()` (the window manager) | Roboto, Roboto Bold, CJK, emoji |

Deliberately not the whole open-fonts collection: the provider cannot be
enumerated, and registering every face would cost every process a large parse
at every launch for faces it never draws. Bold is its own entry because
nothing synthesises a bold -- asking for Roboto alone yields the regular face,
and a bold title silently falls back.

## How

- `plan_requests` maps the plan to `fuchsia.fonts/TypefaceRequest`s (pure).
- `fetch_all` / `connect_and_fetch` issue them and return `LoadedFace`s.
  `FontCache` dedups by the FIDL's `buffer_id` -- equal ids hold equal bytes
  -- so the two plans share blobs.
- Each returned VMO is **mapped read-only**, not copied: about 29 MB of
  typefaces cost +10 ms at launch and zero private memory (the copying
  version measured +255 ms and 29 MB of heap). A VMO the kernel refuses to
  map is copied instead, with a warning.
- A `.ttc` collection (Noto Sans CJK) registers every face it holds, so the
  per-language CJK families cosmic-text asks for by name all resolve from one
  buffer.

## Degrading

Nothing here panics or returns a fatal error. An unrouted provider, a closed
channel or an unmatched family gives one `WARN` and a short (or empty) result,
and the caller renders with its embedded Latin floor. Remember that **a font
stack degrades silently in every axis** -- family, weight, code point -- so the
absence of a warning proves nothing; measure the ink.

A component needs `fuchsia.fonts.Provider` in its manifest, usually as
`availability: "optional"`.

## Source

- `src/plan.rs` -- `FamilySpec`, `FontPlan`, the probes, `plan_requests`
  (pure).
- `src/cache.rs` -- `FontCache`, `FontData` (mapped or owned bytes).
- `src/fetch.rs` -- the FIDL calls and the mapping.
- `src/lib.rs` -- the public surface and `LoadedFace`.

Design: `../documentation/k2_font_provider_stack.md` (and
`k2b_wm_chrome_font.md` for the window manager's use).

## Tests

```sh
fx test camellia_fonts_tests
```
