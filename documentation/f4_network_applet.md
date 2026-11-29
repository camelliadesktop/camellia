# F4: the network applet -- status now (F4a), Wi-Fi after the NUC (F4b)

Status: **F4a implemented, F4b skeleton** (2026-11-25; decisions in §8,
close-out in §9). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F4a / F4b. Builds on F0 (applets as
static children) and F5 (the audio applet, its model).

## 1. Goals and non-goals

**Goals (F4a, built and tested now)**

1. A **network applet** in the panel: one icon for the machine's connection
   -- wired or wireless, and **online, limited or offline** by the
   platform's own internet check.
2. A **popup** on click: the internet state, then each interface (name,
   Wired / Wi-Fi, connected or not, its addresses).
3. Read-only: F4a changes nothing on the machine.

**Goals (F4b, designed now, built as a skeleton, finished after H0a)**

4. The popup's **Wi-Fi section**: Wi-Fi on/off, nearby networks by signal,
   connect (open and saved networks; a password for a new one), forget.
5. The skeleton lands with F4a: the Wi-Fi model (scan results, client state,
   what to show) unit-tested, and the section shown only when the machine has
   a Wi-Fi interface -- so on FEMU (no Wi-Fi) it never appears, and on the
   NUC it is the starting point of H0a's verification.

**Non-goals**

- Network configuration (static addresses, DNS, proxies, VPN); a Settings
  page; Ethernet details beyond addresses.
- Hotspot (`AccessPointProvider`); enterprise (802.1X) Wi-Fi.
- Per-account networks: saved Wi-Fi networks are the machine's (wlancfg
  keeps them; §6).

## 2. How networking is observed on Fuchsia

- **`fuchsia.net.interfaces.State.GetWatcher`** (netstack): a `Watcher`
  whose `Watch` hanging get yields `existing` interfaces, then `idle`, then
  `added` / `removed` / `changed` deltas. Each interface's `Properties`:
  `id`, `name`, `port_class` (loopback, blackhole, or a device class:
  `ETHERNET`, `WLAN_CLIENT`, `VIRTUAL`, ...), `online`, `addresses`,
  `has_default_ipv4_route` / `has_default_ipv6_route`. The
  `fidl_fuchsia_net_interfaces_ext` crate (`//src/lib/network`) folds the events into a map (the tree's
  standard client; Camellia uses it rather than hand-rolling the fold).
- **`fuchsia.net.reachability.Monitor.Watch`** (the `reachability`
  component, in workbench): a hanging get of a `Snapshot` --
  `internet_available`, `gateway_reachable`, `dns_active`, `http_active`.
  It is the platform's own probe; Camellia does not ping anything itself.
- **`fuchsia.wlan.policy`** (wlancfg, in workbench): `ClientProvider.
  GetController` gives the **one** controller (a second caller's channel is
  closed: §6) -- `StartClientConnections`, `ScanForNetworks`,
  `SaveNetwork`, `Connect`, `ForgetNetwork`, `GetSavedNetworks`; the
  controller's update channel reports state (`ClientStateSummary`: Wi-Fi
  on or off, each network's `CONNECTING` / `CONNECTED` / `DISCONNECTED` /
  `FAILED`). (`ClientListener`, the read-only state feed, is not offered
  to sessions: §9.2.) Scan results carry each access point's RSSI; the connected
  network's strength is read from the latest scan.

The interfaces state, the reachability monitor and `ClientProvider` are
already offered to the session (`session_manager`'s core shard).

## 3. F4a: the applet

`camellia_network_applet` (new; libcosmic; the panel's static child
`network`, F0 catalogue width 48, default zone `end` **after the volume**:
`end: ["audio", "network", "notifications"]`).

### 3.1 The status

One answer, computed in a pure module from the interfaces map and the
latest reachability snapshot:

| Link (an interface, not loopback, `online`) | Reachability | Status |
|---|---|---|
| none | -- | **Offline** |
| at least one | `internet_available` or `http_active` (§9) | **Online** |
| at least one | not, or no snapshot yet | **Limited** (link, no internet) |

The **primary** interface (what the icon shows): the online one holding a
default route, Ethernet before Wi-Fi, then the lowest id; with none online,
the first non-loopback interface (so an unplugged cable shows a
disconnected wired icon).

Icons (all in the bundled set):

| | Wired | Wi-Fi (F4a: no strength) | Wi-Fi (F4b: by RSSI) |
|---|---|---|---|
| Online | `network-wired-symbolic` | `network-wireless-connected-symbolic` | `network-wireless-signal-{weak,ok,good,excellent}-symbolic` |
| Limited | `network-wired-no-route-symbolic` | `network-wireless-no-route-symbolic` | same |
| Offline | `network-wired-disconnected-symbolic` | `network-wireless-disconnected-symbolic` | same |

No interface at all (neither wired nor Wi-Fi): `network-disconnected-symbolic`.

### 3.2 The popup

```
 Internet         Connected            (or: No internet access / Offline)
 ------------------------------------------------
 [wired icon]  eth0           Wired, connected
               10.0.2.15
               fec0::5054:ff:fe12:3456
 [wifi icon]   wlan0          Wi-Fi, disconnected
 ------------------------------------------------
 (F4b: the Wi-Fi section, §4)
```

Interfaces sorted as the primary rule; loopback and blackhole never shown.
Addresses: IPv4 first, then global IPv6, link-local IPv6 last and dimmed.
They are shown, not copyable: applets have no clipboard route (a
follow-up, if wanted).
Sized arithmetically like the clock's (E5's rule), with a cap and a
scrollable for many interfaces.

### 3.3 Pieces

- `camellia_network` (new crate, pure + client, as `camellia_volume`): the
  status, the primary rule, the icon names, the popup's rows; `client`:
  the interfaces watch (via `fidl_fuchsia_net_interfaces_ext`) and the
  reachability watch. Unit-tested. F4b's Wi-Fi model lives here too (§4.2).
- The applet: the icon, the popup, Inspect `root/network_applet`
  (`status`, `primary`, `interfaces`).

## 4. F4b: Wi-Fi (designed now; skeleton with F4a)

### 4.1 The section

Shown only when an interface's port class is `WLAN_CLIENT` (FEMU never):

```
 Wi-Fi                                        [ toggle ]
 [signal] HomeNetwork      (lock)   Connected
 [signal] Cafe                       Connect
 [signal] Neighbour        (lock)   (password needed)
          ...                         [ Rescan ]
```

- The toggle is `StartClientConnections` / `StopClientConnections`.
- Networks: the latest scan, one row per SSID (strongest BSS), sorted:
  connected, saved, then by signal; hidden SSIDs not listed.
- A click on an open or saved network: `Connect`. On a secured unsaved
  network: a password (§4.3), then `SaveNetwork` and wlancfg connects.
- A saved network's row menu: Forget (`RemoveNetwork`).
- Scanning: on opening the popup and on Rescan; never periodically from the
  panel (wlancfg scans on its own for its saved networks).

### 4.2 The skeleton with F4a

- `camellia_network::wifi` (pure): scan results to rows (dedupe by SSID,
  strongest BSS, sort order), RSSI to the four signal levels, a
  `ClientStateSummary` to the toggle and each row's state, the request for
  a click (connect / ask for a password / nothing). Unit-tested.
- The applet: the section's view, wired to `camellia_network::wifi_client`
  (`perform`: take the controller, do one action, drop it), built and
  routed but exercised only on the NUC. On FEMU: no Wi-Fi interface, no
  section, and the controller is never requested (§6).

### 4.3 The password -- a decision (§8, Q2)

**Popups never take the keyboard today** (keys go to the focused window, or
to a shell surface holding a keyboard grab; a popup sees only Escape, A8 §3).
A password field therefore needs one of:

- **(a) Keyboard for popups.** The WM gives keys to a popup that asks
  (`CreatePopup` gains a keyboard flag; while such a popup is open it owns
  the keyboard, as the launcher's grab does). General -- the launcher-style
  search in any applet would use it -- but a WM change and a new rule in
  `Curtain::keyboard_owner`'s neighbourhood.
- **(b) A small dialog window.** The applet asks the WM for a transient
  "Connect to <SSID>" window (a toplevel the panel opens, focused, centred)
  with the password field; an ordinary window takes keys already. No WM
  change; slightly heavier UX (a window, not inline).
- **(c) The Settings app.** "Connect..." opens Settings' Wi-Fi page, which
  does not exist yet (a Settings page is a non-goal here).

Chosen: **(b)** (§8) -- no new keyboard rule in the WM, and the password
never sits in a panel popup's widget tree; (a) can follow if more applets
need typing.

## 5. Routing

| Capability | From | To | Notes |
|---|---|---|---|
| `fuchsia.net.interfaces.State` | parent | session -> `#camellia_wm` -> `#shell` -> panel -> `#network` | **new**; read-only |
| `fuchsia.net.reachability.Monitor` | parent | same | **new**; read-only |
| `fuchsia.wlan.policy.ClientProvider` | parent | same | **new** (F4b skeleton); the only controller |

As F5: the collection offer to `#shell` reaches every shell surface (the
machine's list, SEC1); the panel offers each to `#network` alone, and the
panel's test holds that.

## 6. Security

- F4a is read-only: interface names, addresses and reachability --
  low-sensitivity, shown to the person at the machine.
- **`ClientProvider` is the machine's single Wi-Fi controller**: whoever
  holds it decides what the machine joins. Only the panel's `network`
  applet is offered it (by routing; no app gets it). The applet requests the
  controller only when a Wi-Fi interface exists and the popup is used, and
  holds it for one action at a time (`wifi_client::perform`), so it never
  holds the machine's Wi-Fi hostage and a future Settings page can take it.
- **Who may change Wi-Fi**: any logged-in account (§8). Saved networks and
  their passwords are machine-wide (wlancfg's store), so one user's saved
  network is every user's.
- Passwords: entered in the dialog (§4.3 b), sent once in `SaveNetwork`,
  never logged, never in Inspect, wiped from the widget's state after
  sending (`camellia_accounts/src/secret.rs`'s rule: the tree's `zeroize`
  is a no-op).

## 7. Tests

- **Unit**: `camellia_network` -- status table, primary rule, icons, popup
  rows and address order; `wifi` -- dedupe, sort, signal levels, click
  requests, state summary. The panel's catalogue / manifest / offers test.
- **T3 `network_applet`** on FEMU (its virtual Ethernet, `eth0`-like, is
  online with internet through the host): the icon is wired-online (Inspect
  `status = online`, `primary` wired), the popup opens and lists the
  interface with its IPv4 address (Inspect `interfaces`), a golden of the
  popup with the addresses masked or stable (FEMU's slirp address is
  stable: 10.0.2.15). Offline cannot be produced on FEMU from a scenario
  (no way to unplug); the status table's unit tests cover it.
- **F4b**: unit tests only now; on the NUC (H0a): scan, connect to a
  secured network, forget, toggle.

## 8. Decisions (operator)

1. (2026-11-25) F4a now, plus F4b's design and skeleton; connected means
   **internet reachability**; the popup shows **per-interface details**;
   the applet sits **after the volume**.
2. **The Wi-Fi password is typed in a dialog window** (§4.3 b): a focused
   "Connect to <SSID>" window the applet opens; no WM keyboard change.
3. **Any logged-in account may change Wi-Fi**; saved networks are
   machine-wide (wlancfg's store).

## 9. Close-out (2026-11-25)

### 9.1 What landed

- **`camellia_network`** (new crate):
  - the pure model: the status table, the primary rule, the icons, the
    rows and the address order;
  - `wifi`, F4b's model: rows deduped by SSID with the strongest access
    point, the sort order, signal levels, what a click asks for;
  - `client`: the interfaces watch (`fidl_fuchsia_net_interfaces_ext`'s
    map; a list sent once the existing interfaces are known, then on every
    change) and the reachability watch;
  - `wifi_client`: wlancfg's types converted, `Controller`, and `perform`
    (take the controller, do one action, drop it).
- **`camellia_network_applet`**: the panel's static child `network`, in
  zone `end` after the volume. It is offered the interfaces state, the
  reachability monitor and `ClientProvider` alone (the panel's test holds
  this). It shows the icon and the popup (the internet line, each
  interface, its addresses). The Wi-Fi section appears with a Wi-Fi
  interface only, and opening the popup then scans. Inspect
  `root/network_applet`: `status`, `primary`, `interfaces`, `popup_open`,
  `wifi_shown`.

### 9.2 Found

1. **`ClientListener` is not offered to sessions** (`session_manager`
   offers `ClientProvider` and `AccessPointProvider` only). Rather than
   patch the platform, the Wi-Fi state comes from the controller's own
   update channel while an action holds it: every scan returns the
   latest `ClientStateSummary`, and any change is followed by a scan.
2. **The platform's internet check is a ping**, which QEMU's user
   networking never answers (and nor does a network that blocks ICMP), so
   FEMU sat at "limited". The applet counts `http_active` too: a fetch of
   a known 204 page, which a captive portal answers otherwise. §3.1's
   table is updated.
3. FEMU's IPv6 addresses are privacy addresses, new each boot. The golden
   crops the popup above them (the internet line, the interface and
   10.0.2.15).

### 9.3 Tests

- Unit:
  - `camellia_network`: the status table, the primary rule, icons,
    address order, `has_wifi`;
  - `wifi`: signal levels, dedupe and sort, labels, clicks, unsupported
    networks, the connected signal;
  - `wifi_client`: state and scan conversions, identity round trip,
    `wipe`;
  - the applet's popup height;
  - the panel's catalogue, manifest and offers.
- T3 `network_applet`:
  - FEMU's Ethernet is the primary interface and the status is online;
  - no Wi-Fi section;
  - the popup opens;
  - a golden of the popup's top.
- `audio_applet` moved with the bar (the volume is now second from the
  right).

### 9.4 Remaining for F4b (on the NUC, H0a)

- The password dialog: a focused "Connect to <SSID>" window (§4.3, §8).
  Today a click on a secured, unsaved network says it needs a password and
  does nothing else.
- Verify scan, connect, forget and the toggle against a real Wi-Fi
  interface. A right click forgets today; a row menu may be wanted.
- The panel icon's signal level comes from the latest scan, so it is
  current only after the popup has been opened. If that is not enough,
  wlancfg's state would need `ClientListener` offered to sessions.
