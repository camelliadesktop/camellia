# Contributors

Camellia's own code is copyright **The Camellia Contributors**: the people
listed below. Each source file written for Camellia carries the header

```
// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
```

and is licensed as [LICENSE](LICENSE) describes.

## Authors

- Pavlos Papaefstathiou

To contribute, add your name here in the same change as your first
contribution.

---

## Built on

Camellia stands on the work of many open-source projects. The ones below are
used directly; each keeps its own licence, and the files Camellia carries
from them keep their own headers. [LICENSE](LICENSE) explains how they fit
together, and [NOTICE](NOTICE) holds the attributions their licences require.

### The platform

| Project | Use | Licence |
|---|---|---|
| [Fuchsia](https://fuchsia.dev) | the operating system Camellia runs on and builds in: Zircon, the component framework, Scenic and Flatland, Fxfs, the package system, the build | BSD-3-Clause (some components MIT or Apache-2.0) |

### COSMIC

| Project | Use | Licence |
|---|---|---|
| [libcosmic](https://github.com/pop-os/libcosmic) | the toolkit every Camellia app and shell component is built on (forked for Fuchsia) | MPL-2.0 |
| [COSMIC's iced fork](https://github.com/pop-os/iced) | the UI library inside libcosmic (forked) | MIT |
| [cosmic-text](https://github.com/pop-os/cosmic-text) | text shaping and layout, in apps and the window manager | MIT OR Apache-2.0 |
| [cosmic-files](https://github.com/pop-os/cosmic-files) | the Files app and the system file chooser (ported) | GPL-3.0 |
| [cosmic-edit](https://github.com/pop-os/cosmic-edit) | the Text Editor (ported) | GPL-3.0 |
| [cosmic-syntax-theme](https://github.com/pop-os/cosmic-syntax-theme) | the Text Editor's syntax themes | MPL-2.0 |
| [cosmic-icons](https://github.com/pop-os/cosmic-icons) | the icon set | CC-BY-SA-4.0 |
| [cosmic-wallpapers](https://github.com/pop-os/cosmic-wallpapers) | two of the default wallpapers | per image (NASA media guidelines) |
| [COSMIC](https://github.com/pop-os/cosmic-epoch) desktop | the design and behaviour Camellia's shell follows (a reference; no code copied) | GPL-3.0 |

### Windowing and rendering

| Project | Use | Licence |
|---|---|---|
| [winit](https://github.com/rust-windowing/winit) (pop-os fork) | windowing; Camellia adds a Fuchsia backend | Apache-2.0 |
| [softbuffer](https://github.com/rust-windowing/softbuffer) (and pop-os's fork) | CPU frame presentation; Camellia adds a Fuchsia backend | MIT OR Apache-2.0 |
| [raw-window-handle](https://github.com/rust-windowing/raw-window-handle) | window handles; Camellia adds a Fuchsia variant | MIT OR Apache-2.0 OR Zlib |
| [window_clipboard](https://github.com/pop-os/window_clipboard) | clipboard and drag-and-drop; Camellia adds a Fuchsia platform | MIT |
| [iced](https://github.com/iced-rs/iced) 0.14 | the second, plain iced backend and its test app | MIT |
| [tiny-skia](https://github.com/RazrFalcon/tiny-skia) | CPU rasterization, in apps and the window manager's chrome | BSD-3-Clause |
| [wgpu](https://github.com/gfx-rs/wgpu) | GPU rendering through Vulkan | MIT OR Apache-2.0 |
| [cryoglyph](https://github.com/iced-rs/cryoglyph) | GPU text rendering | MIT OR Apache-2.0 OR Zlib |
| [lilt](https://github.com/cyypherus/lilt) | the window manager's animation easing | MIT |
| [fontdb](https://github.com/RazrFalcon/fontdb), swash, harfrust, rustybuzz, resvg / usvg | fonts, shaping and SVG icons | MIT or Apache-2.0 |

### Libraries for apps and services

| Project | Use | Licence |
|---|---|---|
| [tokio](https://tokio.rs) | the apps' async runtime | MIT |
| [ron](https://github.com/ron-rs/ron) | the settings and app-metadata format | MIT OR Apache-2.0 |
| [argon2](https://github.com/RustCrypto/password-hashes) | deriving account keys from passphrases | MIT OR Apache-2.0 |
| [syntect](https://github.com/trishume/syntect) | the Text Editor's syntax highlighting | MIT |
| [compio](https://github.com/compio-rs/compio), atomic-write-file, recently-used-xbel, trash, notify | file operations in the Files app (forked where Fuchsia needed it) | MIT or MPL-2.0 |
| [ICU4X](https://github.com/unicode-org/icu4x) | internationalisation in the Files app | Unicode-3.0 |
| [Fluent](https://projectfluent.org) / i18n-embed | translations in libcosmic and the apps | MIT OR Apache-2.0 / MIT |

These and the rest of the Rust crates in Camellia's graph are vendored
under `//third_party/rust_crates`, each with its licence file.

### Fonts, wallpapers and data

| Project | Use | Licence |
|---|---|---|
| [IBM Plex](https://github.com/IBM/plex) | the default interface font and its script families | SIL OFL 1.1 |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) | the default monospace font | SIL OFL 1.1 |
| Inter, Noto, Source Sans / Serif / Code, Fira Sans / Code, Lato, Cantarell, Literata, Cascadia Code, Open Sans | the font library | SIL OFL 1.1 |
| Roboto | the window manager's fallback font | Apache-2.0 |
| [gnome-backgrounds](https://gitlab.gnome.org/GNOME/gnome-backgrounds) | fourteen of the default wallpapers | CC BY-SA 3.0 |
| [xkeyboard-config](https://gitlab.freedesktop.org/xkeyboard-config/xkeyboard-config) | the keyboard layout tables (generated from it) | MIT-style (its COPYING) |

Thank you to everyone who built them.
