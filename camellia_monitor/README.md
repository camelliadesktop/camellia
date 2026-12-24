# camellia_monitor

The System Monitor's model: what each platform source answers goes in,
what a page shows comes out. It is pure. The app (`camellia_monitor_app`)
owns the connections, the timers and the job-tree walk; the panel's
monitor applet (M1 step 6) shares the CPU, memory, pressure and health
halves.

An app is counted whole: its instances (New Window) are one row.

## Modules

- **`classify.rs`**: a moniker is an app's (a child of the user layer's
  `#elements`, `#files_app` or `#applets`, by app id; a component an app
  started is the app's), the session's, or the system's.
- **`snapshot.rs`**: memory_monitor2's `GetAbridgedSnapshot` (zstd plus FIDL
  persistence) decoded and attributed by the platform's own
  `attribution_processing`: Private, Scaled and Total per principal. Each
  principal also gets its jobs, which are the ones it claims and their
  descendants, stopping at a job another principal claims (where memory
  attribution also stops), and the processes in them. A job given on is
  only the end of the chain's; a process claimed directly is its
  claimant's. A snapshot the platform code would unwrap, panic or loop on
  (a missing field, an unknown description, a VMO ancestry through koid
  0, a task or a cycle) is refused.
- **`apps.rs`**: the Apps page's rows, every principal of an app summed
  under its id (Private and Scaled, which add up; Total would not).
- **`cpu.rs`**: per-core busy from `GetCpuStats` deltas (a core with no
  idle time makes a sample incomparable, not 100% busy); a component's CPU
  is the sum of its jobs' rates (the kernel does not fold child jobs into
  a job's figure).
- **`health.rs`**: when a failed source is tried again: never, if it never
  answered (not routed); after 2 s doubling to a minute, if it did.
- **`pressure.rs`**: the memory pressure level and its words.
- **`rate.rs`**: keyed counter rates per second. A counter that goes
  backwards (a restart, or a child job that ended) has no rate for that
  interval, never a negative one.
- **`memory.rs`**: the kernel's memory statistics as the breakdown (free,
  loaned free pages included; VMOs and their reclaimable part, kernel,
  compressed, other).
- **`graphics.rs`**, **`disk.rs`**, **`network.rs`**: the Inspect readings.
  - An app runtime's per-window `presents_total` and its renderer; sysmem's
    buffer collections with their clients' process koids, summed per app.
    These are the apps' own word: every sum saturates.
  - Fxfs's usage, volumes and store counters, split into apps and system,
    system data, you, other accounts.
  - netstack3's per-device byte counters (loopback hidden).
- **`selectors.rs`**: the ArchiveAccessor selectors that fetch exactly
  those properties.
- **`ring.rs`**: the graphs' fixed-size history.

## Measured (FEMU, 2026-12-18)

The app's step 4 probe ran this crate on a real system: 134 principals,
a 234 KiB snapshot read in 55 ms and attributed in 25 ms, and a walk of all
121 jobs in 702 us that reached every job the snapshot named.

## Tests

`fx test camellia_monitor_tests`

## Design

[documentation/m1_system_monitor.md](../documentation/m1_system_monitor.md)
(§4: the sources, §5: the pieces, §10.3: this step).
