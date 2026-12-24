# files-ctl

S2's developer tool: Open With and the user's `files/` from `ffx`, until
the Files app (S5) exists. `camellia_files_ctl` in the session is a
namespace holding `camellia.files.OpenWith` and the user's `files/`
read/write; the tool runs inside it:

```sh
ffx component explore core/session-manager/session:session/camellia_files_ctl -l namespace \
    --tools fuchsia-pkg://fuchsia.com/camellia_files_ctl \
    -c 'files-ctl open-with org.camelliadesktop.CosmicHello Notes/hello.txt'
```

| command | does |
|---|---|
| `files-ctl put <path> <text>` | writes `files/<path>` (folders made) |
| `files-ctl fill <path> <MiB>` | writes a file of that size, for a copy long enough to interrupt |
| `files-ctl size <path>` | prints its size in bytes, or `absent` |
| `files-ctl rm <path>` | removes the file, if it is there |
| `files-ctl cat <path>` | prints `files/<path>` |
| `files-ctl ls [<path>]` | lists `files/<path>` |
| `files-ctl open-with [--read-only] <app id> <path>...` | gives the files to the app (starts it or brings it forward) |

The golden harness runs it with a `files` step (`testing/golden/scenarios.toml`).
See `documentation/s2_open_with.md`.
