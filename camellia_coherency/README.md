# camellia_coherency

The sysmem **cache-coherency policy** for every CPU-written buffer in
Camellia (ROADMAP_LIBCOSMIC.md B14), shared by `winit_fuchsia_runtime`,
`iced_fuchsia` and `camellia_wm` so the rule exists once.

**Status: wired on every writer and unit-tested; not yet verified on
hardware.** The acceptance — the negotiated domain on a VIM3, artifact-free
rendering, and a negative control with the clean disabled — waits for a VIM3
target. See `documentation/b14_cache_coherency.md` §7-§8.

## The rule

sysmem negotiates a coherency domain per collection:

| Domain | x86-64 | ARM |
|---|---|---|
| `CPU` | nothing | nothing |
| `RAM` | nothing (devices snoop the CPU caches) | **clean** the rows written, before the present |
| `INACCESSIBLE` | impossible for a CPU writer (logged as an error) | same |
| unknown | nothing | clean (conservative) |

The clean is gated by `CLEAN_ON_THIS_ARCH = cfg!(target_arch = "aarch64")`:
a compile-time constant, so on x64 the whole path is folded away and costs
nothing, while the ARM code is still type-checked in every x64 build.

## Using it

```rust
let domain = camellia_coherency::domain_of!(settings);   // &SingleBufferSettings
camellia_coherency::log_domain("my writer", domain);
let cleaner = camellia_coherency::Cleaner::new(vmo, domain); // keep the VMO
// ... write pixels ...
cleaner.clean_range(camellia_coherency::covering_range(stride, height, spans));
// ... then present
```

`domain_of!` reads the FIDL enum through `into_primitive()`, so a writer does
not need a direct `fuchsia.sysmem2` dependency.

## Tests

```sh
fx test camellia_coherency_tests
```

The policy table is tested in full on any architecture (the architecture is a
parameter); `this_architecture_cleans_only_if_it_is_arm` pins the x64
guarantee on FEMU and the opposite on an ARM build.
