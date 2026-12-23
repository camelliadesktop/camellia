# camellia_monitor_applet

M1: the panel's CPU and memory at a glance. A static child of
`camellia_panel` (`monitor`, zone `end`), **off** until an account turns it
on in Settings > Dock & Panel.

- In the bar: two sparklines of the last 20 seconds, CPU (accent) over
  memory (purple; the warning or destructive colour while memory pressure is
  not normal).
- The popup: the last minute's graphs, CPU and memory used, the pressure
  level, and the shortcut that opens the System Monitor
  (`Mod+Shift+Escape`; the text is fixed, so a rebound shortcut is not
  reflected). There is no button: an applet holds nothing that opens a
  privileged window (operator, 2026-12-19).

Sources: `fuchsia.kernel.Stats` once a second while the applet is shown
(the runtime's park signal stops it) and one `fuchsia.memorypressure`
watcher; the arithmetic is `camellia_monitor`'s, the graph widget and
formatting the System Monitor's (`../camellia_monitor_app/src/{graph,
format}.rs`, by path).

A source that fails after answering is tried again (2 s, doubling, at most
a minute; `camellia_monitor::health`); the pressure level reads "unknown"
until the first answer and after a watcher closes, never a stale level.

Pure logic: `src/readings.rs`. Inspect: `root/monitor_applet/{samples_total,
cpu_percent, memory_percent, pressure (normal, warning, critical or
unknown), popup_open}`.

Design: [documentation/m1_system_monitor.md](../documentation/m1_system_monitor.md) §5.5.
