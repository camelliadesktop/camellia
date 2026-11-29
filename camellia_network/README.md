# camellia_network

The machine's network as the panel presents it: the logic and the platform
connections behind the network applet (`camellia_network_applet`).

## Modules

- **`lib.rs`** (pure): the interfaces and the platform's reachability answer
  go in; the status (online, limited -- a link but no internet -- or offline), the primary interface, the
  bar's icon and the popup's rows and addresses come out.
- **`client.rs`**: the read-only connections, netstack's interfaces
  (`fuchsia.net.interfaces`) and the platform's reachability check
  (`fuchsia.net.reachability`). Plain futures run on the runtime's worker.
- **`wifi.rs`** (pure): the Wi-Fi section's model. Scan results, saved
  networks and the client state go in; the rows, the on/off toggle and what
  a click asks for come out.
- **`wifi_client.rs`**: wlancfg's client side (`fuchsia.wlan.policy`),
  converted to `wifi`'s types. **`ClientProvider` is the machine's single
  controller**, and a second `GetController` closes the newcomer, so a
  `Controller` is acquired for one action (enable, scan, connect, save,
  forget) and dropped after it, never held. Passwords are wiped after use.

## Status

The wired view (interfaces, addresses, reachability) works on FEMU and is
tested by the `network_applet` golden scenario. The Wi-Fi section is built,
routed and unit-tested in its conversions, but has not run on hardware
with Wi-Fi yet (it waits on the Intel NUC bring-up).

## Tests

`fx test camellia_network_tests`

## Design

[documentation/f4_network_applet.md](../documentation/f4_network_applet.md)
(§4: Wi-Fi, §6: the single controller).
