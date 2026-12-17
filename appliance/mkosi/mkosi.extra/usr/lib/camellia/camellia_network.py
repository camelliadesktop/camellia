#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""camellia-network-prompt: a network before Camellia starts (H0d B5).

Run by the `camellia` user's login on tty1, before X
(documentation/h0d_appliance_live_image.md section 7.2, decision 10). The
host's NetworkManager brings up a cable or a known Wi-Fi by itself; Fuchsia
reaches the network through it, behind the emulator's NAT. When there is no
connection after a short wait and the machine has a network card, this runs
`nmtui-connect` on the console to choose a Wi-Fi network (or to wait while a
cable is plugged in), then starts Camellia whatever the outcome: Camellia
works offline. Connections are saved on the root partition (NetworkManager's
keyfiles), so a known network is joined by itself on the next boot.
"""

import subprocess
import sys

TAG = "camellia-network"
# NetworkManager usually connects a cable or a known Wi-Fi in a few seconds.
ONLINE_WAIT_S = 20
# After the prompt: the connection just chosen, or the cable just plugged.
AFTER_PROMPT_WAIT_S = 15
NETWORK_TYPES = ("ethernet", "wifi")


# -- pure (host-tested in appliance/test_camellia_network.py) ----------------


def parse_devices(terse):
    """[(type, state)] from `nmcli -t -f TYPE,STATE device`."""
    devices = []
    for line in terse.splitlines():
        if ":" in line:
            kind, state = line.split(":", 1)
            devices.append((kind, state))
    return devices


def plan(online, devices):
    """What to do: "online", "ask" (a card but no connection), or
    "no-device" (nothing to connect with: carry on offline)."""
    if online:
        return "online"
    if any(kind in NETWORK_TYPES for kind, _ in devices):
        return "ask"
    return "no-device"


# -- side effects ---------------------------------------------------------------


def log(message):
    """To the journal (and so a serial console, where there is one), and to
    the screen."""
    print(message, flush=True)
    # Info, not logger's notice: the console shows notices in bold.
    subprocess.run(
        ["logger", "-t", TAG, "-p", "user.info", message], check=False
    )


def online(timeout_s):
    return (
        subprocess.run(
            ["nm-online", "-q", "-t", str(timeout_s)], check=False
        ).returncode
        == 0
    )


def devices():
    result = subprocess.run(
        ["nmcli", "-t", "-f", "TYPE,STATE", "device"],
        capture_output=True,
        text=True,
        check=False,
    )
    return parse_devices(result.stdout)


def main():
    print("Looking for a network...", flush=True)
    try:
        action = plan(online(ONLINE_WAIT_S), devices())
    except OSError as e:
        log(f"NetworkManager is not available ({e}): starting offline")
        return 0
    if action == "online":
        log("online")
    elif action == "no-device":
        log("no network card: starting offline")
    else:
        log("no network: asking (nmtui-connect)")
        subprocess.run(["nmtui-connect"], check=False)
        if online(AFTER_PROMPT_WAIT_S):
            log("online after the prompt")
        else:
            log("still no network: starting offline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
