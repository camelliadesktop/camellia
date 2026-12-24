# Camellia Play

`camellia_play` is Camellia's libcosmic media player for Fuchsia. It renders
its toolbar, URL bar, and transport controls in libcosmic and embeds
`camellia-media-player`'s video output directly inside a zero-copy Flatland
child viewport (`winit_fuchsia_runtime::shell::embed_child_viewport`).

## Features

- **Bundled sample video:** auto-loads `/pkg/data/sample.mp4` on launch (also
  reachable anytime via the **Sample** button).
- **Local files:** click **Open…** to pick local media files from Videos,
  Music, or Documents through Camellia's system file chooser, or open videos
  directly from **Files** / a dock drop (**Open With**, `video/*` and
  `audio/*`).
- **Remote URLs:** paste an `http://` or `https://` media URL (`Ctrl+V`) into
  the top bar and press **Enter** or **Load**. Remote media is downloaded to
  private `/tmp/video_cache.mp4` (capped at 128 MiB) before handing the file
  channel to `camellia-media-player`.
- **Playback controls:** Play / Pause toggle, Restart (seek to `0`),
  interactive seek slider, elapsed / total timestamps, and inline status /
  error messages.
- **Clean source switching:** each newly loaded file or URL opens a fresh
  `camellia.media.playback.Player` isolate and replaces the embedded Flatland
  viewport in place, so resolution or audio-format changes never conflict with
  the previous stream.

## Default Startup Source (Structured Configuration)

The startup source defaults to `/pkg/data/sample.mp4` via Fuchsia Structured
Configuration in [config/default_values.json5](config/default_values.json5):

```json5
{
  url: "/pkg/data/sample.mp4",
}
```

You can point `url` at either a packaged file or an `http://` / `https://` URL
and rebuild (`fx build`), or switch sources interactively at runtime from the
app's toolbar.

## Capabilities & Network Requirements

To play local files and remote HTTP/HTTPS streams, `camellia_play` uses:

1. **User files & Open With:** `user_files.shard.cml` (`/documents`,
   `/media/videos`, `/media/music`, `camellia.files.FileChooser`) and
   `document_handler.shard.cml`.
2. **Root SSL Certificates (`root-ssl-certificates`):** mapped to
   `/config/ssl` for HTTPS downloads (`fuchsia-hyper` / `rustls`).
3. **DNS & Networking:** `fuchsia.net.http.Loader`, `fuchsia.net.name.Lookup`,
   `fuchsia.posix.socket.Provider` (granted via `app.ron` `network` permission).
4. **Temporary Storage (`storage: "tmp"`):** `/tmp/video_cache.mp4` download
   cache.
5. **Media & UI:** `camellia.media.playback.Player`, Flatland, sysmem, Theme,
   Keyboard, and `/icons`.

## Supported Formats

### Video Formats
* **H.264** — *Standard/Recommended format*
* **VP9** / **VP8**
* **MPEG-4**
* **Theora**

> [!WARNING]
> HEVC/H.265 is **not supported** by the media player software decoder. If H.265 is used, codec initialization will fail and the Sysmem buffer allocation will time out.

### Audio Formats
* **AAC** / **AAC LATM**
* **MP3**
* **Opus**
* **Vorbis**
* **FLAC**
* **LPCM (Linear PCM)**
* **PCM A-Law** / **PCM Mu-Law**
* **SBC**
* **AMR-NB** / **AMR-WB**
* **AptX**
* **GSM-MS**

## Languages

Eleven, in `i18n/` ([camellia_l10n](../camellia_l10n/README.md)); the name and
summary the launcher and the Store show are in `app.ron`.

## Tests

```sh
fx test camellia_play_tests
```
