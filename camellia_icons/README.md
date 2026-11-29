# camellia_icons

The shared icon source (ROADMAP K1): a small component that serves COSMIC's
icon set -- 622 SVGs vendored from `pop-os/cosmic-icons` -- as a read-only
`icons` directory. Every Camellia component reads `/icons/<name>.svg` at run
time instead of embedding icons, so the bytes live in one content-addressed
package and a process maps only the icons it draws.

## How it works

- `BUILD.gn` packages every file listed in `icon_sources.gni` at
  `/pkg/data/icons/`.
- `src/main.rs` forwards that directory onto its outgoing directory as
  `icons` (the in-tree `package-directory-exposer` pattern), which
  `meta/camellia_icons.cml` declares and exposes.
- `camellia_session` runs it as a static child and offers `icons` to the
  window manager and every element; the window manager offers it on to
  `#shell`, `#settings` and `#store`, and the panel to `#applets`.
- libcosmic's Fuchsia branch (`src/widget/icon/bundle.rs` in the fork) reads
  `/icons/<name>.svg`, so `icon::from_name("...")` in any Camellia app draws
  from here.

## Using an icon

Name it exactly as the file, without `.svg` -- for example
`icon::from_name("office-calendar-symbolic")`. **A name that is not in the set
renders as nothing, with no warning**, so check `icons/` (or
`icon_sources.gni`) before using a new one. The component also needs the
directory in its manifest:

```
{
    directory: "icons",
    rights: [ "r*" ],
    path: "/icons",
},
```

## Updating the set

`icon_sources.gni` and `icons/` are generated. With a `pop-os/cosmic-icons`
checkout:

```sh
python3 third_party_patches/gen_camellia_icons.py /path/to/cosmic-icons
```

It flattens `freedesktop/scalable/<category>/` and then `extra/scalable/`
(the latter wins on a name collision, matching libcosmic's own build order),
copies the upstream licence, and rewrites the GN list. Do not edit the list
by hand.

## Licence

The icons are **CC-BY-SA-4.0** (attribution and share-alike on the assets
only, not on Camellia's code); see `//src/camellia/LICENSE` §4 and `NOTICE`.
