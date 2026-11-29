# camellia_network_applet

F4: the panel's network status. A static child of `camellia_panel`
(`network`, zone `end`, after the volume).

- **F4a.** The icon shows the primary interface (wired or Wi-Fi) and the
  machine's status: online (the platform's reachability check says the
  internet is reachable), limited (a link, no internet) or offline. A click
  opens the popup: the internet line and each interface with its addresses.
  Read-only: `fuchsia.net.interfaces.State`, `fuchsia.net.reachability.Monitor`.
- **F4b (skeleton).** With a Wi-Fi interface only (never on FEMU), the popup
  gains a Wi-Fi section over `fuchsia.wlan.policy`: the toggle, nearby
  networks (connected, saved, then by signal), a click connects to an open
  or saved network, a right click forgets a saved one, Rescan. The
  controller (the machine has one) is taken for each action and released.
  The password dialog for a new secured network and the NUC verification
  are F4b's remaining work.

Pure logic: `camellia_network` (status, primary, icons, addresses, the
Wi-Fi model) and the popup's height here. Inspect:
`root/network_applet/{status, primary, interfaces, popup_open, wifi_shown}`.

Design: [documentation/f4_network_applet.md](../documentation/f4_network_applet.md).
