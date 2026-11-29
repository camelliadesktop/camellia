# camellia_relaunch

When to relaunch something that died: capped exponential backoff, reset after
a healthy uptime, and optionally a limit after which the caller gives up.

The window manager uses it for shell surfaces (the panel, dock, launcher,
wallpaper) and the panel for its applets, where an applet that cannot stay
up is eventually given up on.

## API

```rust
let mut policy = RelaunchPolicy::new(base_ms, cap_ms, healthy_ms)
    .giving_up_after(failures);          // optional
match policy.on_exit(uptime_ms) {
    Some(delay_ms) => { /* relaunch after delay_ms */ }
    None => { /* gave up: policy.gave_up() */ }
}
```

`on_exit` doubles the delay after each failure up to `cap_ms`, and starts
again from `base_ms` once something has run for `healthy_ms`. `reset()`
forgets the history.

Pure: the caller supplies the uptime and applies the delay, so a whole crash
storm is tested without a clock.

## Used by

`camellia_wm` (shell surfaces), `camellia_panel` (applets).

## Tests

`fx test camellia_relaunch_tests`

## Design

[documentation/e1_shell_surface_embedding.md](../documentation/e1_shell_surface_embedding.md)
§7.5 (the backoff), and
[documentation/f0_applet_groundwork.md](../documentation/f0_applet_groundwork.md)
(giving up on an applet).
