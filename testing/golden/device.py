# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Everything B8 does to a live FEMU, in one place.

Each function wraps one `ffx` invocation whose exact form was verified against a
running target while writing the design (doc section 8). They are gathered here
so the harness above reads as a scenario script and so a future `ffx` flag
change is a single-file fix -- and so `test_golden.py` can exercise the
comparator with none of this imported.
"""

import functools
import json
import os
import shlex
import subprocess
import time

# Verified with `ffx inspect list`. The `session:session` collection makes this
# awkward to quote: it must be escaped for selector syntax but NOT for ssh.
SESSION_MONIKER = "core/session-manager/session:session"
WM_MONIKER = f"{SESSION_MONIKER}/camellia_wm"

# G3: the settings provider's `/data`, where its override store (`config.ron`)
# lives -- since U6 the *machine's* (the layer every account starts from).
# `ffx component storage` cannot reach it (no instance id), so the harness
# goes through ssh. The WM has no `/data` since U6: window positions are the
# logged-in account's (`USER_STATE_FILES`).
SETTINGS_DATA_DIR = (
    "/data/persistent/session-manager:0/children/session:session:0"
    "/children/camellia_settings:0/data"
)

DEFAULT_TIMEOUT = 120


class DeviceError(Exception):
    """An ffx invocation failed, or the device did not reach a wanted state."""


_TARGET = None


@functools.cache
def ffx_tool():
    """The `ffx` every call runs: the build's own, not the one on the PATH.

    That one is `fx`'s wrapper, which takes 0.4 s to find the build and start
    this same program: two thirds of a call, and the suite is little but calls.
    The wrapper is the fallback for a tree with no build directory. Either one
    works only from inside the tree.
    """
    root = os.environ.get("FUCHSIA_DIR") or os.path.abspath(
        os.path.join(os.path.dirname(__file__), *[".."] * 4)
    )
    try:
        with open(os.path.join(root, ".fx-build-dir")) as f:
            tool = os.path.join(root, f.read().strip(), "host_x64", "ffx")
    except OSError:
        return "ffx"
    return tool if os.path.isfile(tool) and os.access(tool, os.X_OK) else "ffx"


def target():
    """The target every call names with `-t`, resolved once per run.

    T2: **naming the target is a 10x speed-up.** With no default target set,
    every `ffx` call runs discovery to find "the one connected target", and
    discovery waits out `discovery.timeout` (2000 ms) first -- so each Inspect
    read cost 2.2 s and each `explore` 2.5 s, where `-t` makes them 0.22 s and
    0.48 s. `$FUCHSIA_NODENAME` wins (what `fx -t` sets); otherwise the single
    connected target is used, and more than one is an error rather than a
    guess.
    """
    global _TARGET
    if _TARGET is None:
        name = os.environ.get("FUCHSIA_NODENAME")
        if not name:
            proc = subprocess.run(
                [ffx_tool(), "--machine", "json", "target", "list"],
                capture_output=True,
                text=True,
                timeout=DEFAULT_TIMEOUT,
            )
            try:
                names = [t["nodename"] for t in json.loads(proc.stdout or "[]")]
            except (json.JSONDecodeError, KeyError, TypeError) as exc:
                raise DeviceError(f"could not list targets: {exc}") from exc
            if len(names) != 1:
                raise DeviceError(
                    f"found {len(names)} targets {names}; set FUCHSIA_NODENAME to pick one"
                )
            name = names[0]
        _TARGET = name
    return _TARGET


def _ffx(args, timeout=DEFAULT_TIMEOUT, check=True):
    proc = subprocess.run(
        [ffx_tool(), "-t", target(), *args],
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    if check and proc.returncode != 0:
        raise DeviceError(
            f"ffx {' '.join(args)} failed ({proc.returncode}): "
            f"{proc.stderr.strip() or proc.stdout.strip()}"
        )
    return proc


def ssh(command, timeout=DEFAULT_TIMEOUT, stdin=None):
    """Run a shell command on the device, returning stdout."""
    proc = subprocess.run(
        [ffx_tool(), "-t", target(), "target", "ssh", command],
        capture_output=True,
        text=True,
        timeout=timeout,
        input=stdin,
    )
    if proc.returncode != 0:
        raise DeviceError(f"ssh {command!r} failed: {proc.stderr.strip()}")
    return proc.stdout


def push_wm_file(name, contents, directory):
    """Write one file into a component's data directory (the WM's by default).

    The directory is created if needed: component storage lays it out on the
    component's first use, and a freshly deployed provider that has never run
    (the first run after a build that added it) has none yet.
    """
    quoted = shlex.quote(directory)
    ssh(
        f"mkdir -p {quoted}; cat > {shlex.quote(directory + '/' + name)}",
        stdin=contents,
    )


def read_wm_file(name, directory):
    """Read one file from a component's data directory, or None if absent."""
    try:
        return ssh(f"cat {shlex.quote(directory + '/' + name)}")
    except DeviceError:
        return None


def remove_wm_file(name, directory):
    """Delete one file from a component's data directory; missing is not an error."""
    path = shlex.quote(directory + "/" + name)
    ssh(f"rm -f {path} 2>/dev/null; true")


def screenshot(directory):
    """Capture the framebuffer as raw BGRA, returning the file's bytes.

    Raw rather than PNG on purpose (design section 8.2): the capture is tightly
    packed with no stride padding, it skips a decompress, and it avoids ffx's
    quirk of padding a `--format png` file out to the raw buffer size.
    """
    os.makedirs(directory, exist_ok=True)
    _ffx(["target", "screenshot", "-d", directory, "--format", "bgra"])
    path = os.path.join(directory, "screenshot.bgra")
    with open(path, "rb") as handle:
        return handle.read()


def screenshot_stable(
    directory, still_for=5.0, timeout=60.0, required=3, regions=None
):
    """Capture repeatedly until `required` consecutive frames are identical.

    E5: `regions` (a list of `(x, y, w, h)` in framebuffer pixels) restricts
    the comparison to those rectangles -- **stable where we look**. A panel
    on screen changes its clock's seconds digit every second, so with one up
    a whole frame can never be identical three times running, while the
    crops a scenario pins are perfectly still. The full frame is still what is
    returned.

    **This, not `settle`, is what makes a capture safe.** `settle` watches the
    *WM's* `presents_total`, and a client that repaints its own content presents
    on its own Flatland session -- the WM never presents, so its counter stays
    frozen while the screen is still changing. B8's first verification run
    caught exactly that: the CSD scenario's goldens were captured with
    libcosmic's window controls in their focused colour (`#63D0DF`) and
    reproduced with them still unfocused (`#6E6E6E`), because the app had not
    yet repainted for the focus it had been given.

    Comparing whole frames needs no per-client instrumentation and works for any
    client, which a counter-based signal cannot. `settle` stays as the cheap
    first gate -- it lets the WM finish its own work before we start paying for
    screenshots.

    **Two identical frames turned out not to be enough.** A libcosmic client can
    take seconds to reach its first paint, and the WM is idle while it does, so
    two captures a couple of seconds apart can both catch the *same*
    intermediate scene and "stabilise" on it. That produced a `floating_csd`
    failure which did not reproduce on a plain re-run -- a flake, not a change.
    `required` consecutive matches widen the window a transient has to survive;
    three is enough for this scene set and costs one extra screenshot.

    This cannot be made airtight from outside: nothing publishes "the client has
    finished its first paint", so the harness can only watch the pixels.

    **The window is measured in time, not captures** (T2). "Three identical
    captures" silently meant "still for ~6 s" while each `ffx` call waited out
    a 2 s discovery timeout; once `device.target()` removed that, the same
    three captures spanned ~1 s and the dock scenario -- still settling --
    failed to stabilise in its ten attempts. So: at least `required` identical
    captures **and** at least `still_for` seconds between the first and the
    last of them, within `timeout`.
    """
    deadline = time.monotonic() + timeout
    previous, matches, since = None, 0, None
    while True:
        now = time.monotonic()
        current = screenshot(directory)
        key = _region_bytes(current, regions) if regions else current
        if key == previous:
            matches += 1
        else:
            matches, since = 0, now
        previous = key
        if matches >= required - 1 and now - since >= still_for:
            return current
        if now >= deadline:
            error = DeviceError(
                f"frame never stabilised: not still for {still_for:.0f}s within "
                f"{timeout:.0f}s. Something is animating -- a focused text field "
                "blinks its caret forever (A11), and so does any client animation."
            )
            error.frame = current
            raise error


def _region_bytes(raw, regions, width=1920):
    """The bytes of `raw` (tightly packed BGRA, `width` pixels per row) inside
    each of `regions`, concatenated -- what two captures must agree on."""
    out = []
    for x, y, w, h in regions:
        for row in range(y, y + h):
            start = (row * width + x) * 4
            out.append(raw[start : start + w * 4])
    return b"".join(out)


def explore(moniker, tools_url, command, timeout=DEFAULT_TIMEOUT, check=True):
    """Run a command-line tool inside a session child's namespace.

    `settings-ctl` and `notify-ctl` are never-eager children whose protocols
    are visible only from their own `/svc`, so `ffx component explore
    --tools` is the way to reach them (their READMEs). Resolved first each
    time: a never-started component may not be, and resolving one that is
    costs nothing.
    """
    _ffx(["component", "resolve", moniker], check=False)
    proc = _ffx(
        [
            "component",
            "explore",
            moniker,
            "-l",
            "namespace",
            "--tools",
            tools_url,
            "-c",
            command,
        ],
        timeout=timeout,
        check=check,
    )
    return proc.stdout + ("" if check else proc.stderr)


SETTINGS_CTL_MONIKER = (
    "core/session-manager/session:session/camellia_settings_ctl"
)
SETTINGS_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_settings_ctl"
NOTIFY_CTL_MONIKER = (
    "core/session-manager/session:session/camellia_notifications_ctl"
)
NOTIFY_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_notifications_ctl"
# E4: `wm-ctl` runs inside the launcher's namespace, the one shell surface
# guaranteed to exist under the harness config (the dock is disabled there),
# and holds exactly the privilege that surface holds.
WM_CTL_MONIKER = (
    "core/session-manager/session:session/camellia_wm/shell:launcher"
)
WM_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_wm_ctl"


# F3: power-ctl runs in the toolbox, the only place battery_manager's
# simulator reaches.
POWER_CTL_MONIKER = "toolbox"
POWER_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_power_ctl"


def power_ctl(args):
    """F3: one `power-ctl <args>` command (`battery <percent> <state>
    [minutes]`, `real`, `get`); returns its output."""
    words = " ".join(shlex.quote(w) for w in shlex.split(args))
    return explore(POWER_CTL_MONIKER, POWER_CTL_TOOLS, f"power-ctl {words}")


# U4: files-ctl lives in the user layer, with the files service.
USER_LAYER_MONIKER = f"{SESSION_MONIKER}/user:session"
FILES_CTL_MONIKER = f"{USER_LAYER_MONIKER}/camellia_files_ctl"
FILES_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_files_ctl"


ACCOUNTS_CTL_MONIKER = f"{SESSION_MONIKER}/camellia_accounts_ctl"
ACCOUNTS_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_accounts_ctl"
# U4: the harness's own account, on eng devices only. Apps run only in a
# logged-in user's layer, and there is no greeter yet (U5), so the harness
# logs this one in before it launches anything.
GOLDEN_ACCOUNT = "Golden"
GOLDEN_PASSPHRASE = "camellia test harness key"


def accounts_ctl(args):
    """U2: one `accounts-ctl <args>` command; returns its output."""
    out = explore(
        ACCOUNTS_CTL_MONIKER, ACCOUNTS_CTL_TOOLS, f"accounts-ctl {args}"
    )
    return "".join(
        l
        for l in out.splitlines(keepends=True)
        if not l.startswith("Moniker: ")
    )


def ensure_logged_in():
    """U4: make sure a user is logged in, so apps have somewhere to run.

    Whoever is logged in will do. Otherwise the harness's own account is
    logged in, and created first on a device with no accounts at all (a
    fresh emulator). A device with other accounts but not the harness's
    must be logged in by hand: only an admin can add one.
    """
    state = accounts_ctl("state").strip()
    if state.startswith("active"):
        return
    accounts = [
        line.split(maxsplit=2)
        for line in accounts_ctl("list").splitlines()
        if line.strip()
    ]
    names = [a[2] for a in accounts if len(a) == 3]
    if state.startswith("locked"):
        # U5: a scenario may end on the lock screen. The harness unlocks
        # its own account, and only its own: a wrong guess would count
        # against someone's throttle.
        locked = state.split()[-1]
        if not any(
            a[0] == locked and a[2] == GOLDEN_ACCOUNT
            for a in accounts
            if len(a) == 3
        ):
            raise DeviceError(
                "the session is locked by another account; unlock it by hand"
            )
        out = accounts_ctl(f"unlock '{GOLDEN_PASSPHRASE}'")
        if "unlocked" not in out:
            raise DeviceError(
                f"could not unlock {GOLDEN_ACCOUNT!r}: {out.strip()}"
            )
        return
    if GOLDEN_ACCOUNT not in names:
        if accounts:
            raise DeviceError(
                f"nobody is logged in and there is no {GOLDEN_ACCOUNT!r} account; log in by "
                "hand (accounts-ctl login) before running the harness"
            )
        out = accounts_ctl(
            f"create-first {GOLDEN_ACCOUNT} '{GOLDEN_PASSPHRASE}'"
        )
        if "recovery key" not in out:
            raise DeviceError(
                f"could not create the {GOLDEN_ACCOUNT!r} account: {out.strip()}"
            )
    out = accounts_ctl(f"login {GOLDEN_ACCOUNT} '{GOLDEN_PASSPHRASE}'")
    if "logged in" not in out:
        raise DeviceError(f"could not log in {GOLDEN_ACCOUNT!r}: {out.strip()}")


# U6: what the system layer keeps for the harness's account, on its volume.
# Removed when the harness borrows the device, so its account starts each run
# from the machine's settings (the harness's pins) and no remembered position.
WINDOW_STATES = "state/system/wm/window_states.json"
USER_STATE_FILES = [
    "state/system/settings/config.ron",
    "state/system/settings/library.ron",
    "state/system/settings/theme.ron",
    WINDOW_STATES,
    "state/system/wm/keyboard_layout.ron",
    "state/system/clock/clock.prefs",
]


# U6: a second account for the per-user scenarios, created and removed by
# them (`greeter_login` assumes the harness's account is the only one).
SECOND_ACCOUNT = "Golden2"
SECOND_PASSPHRASE = "camellia second harness key"
# U7: what the harness, as admin, types when it adds the second account.
SECOND_TEMPORARY = "camellia temporary harness key"


def _logout():
    if accounts_ctl("state").strip().startswith(("active", "locked")):
        out = accounts_ctl("logout --force")
        if "logged out" not in out:
            raise DeviceError(f"could not log out: {out.strip()}")


def switch_to_second_account():
    """U6: log in the second account, creating it (as the harness's admin)
    if it does not exist."""
    ensure_logged_in()
    if SECOND_ACCOUNT not in accounts_ctl("list"):
        out = accounts_ctl(
            f"create {SECOND_ACCOUNT} standard '{SECOND_TEMPORARY}' '{GOLDEN_PASSPHRASE}'"
        )
        if "temporary passphrase" not in out:
            raise DeviceError(
                f"could not create {SECOND_ACCOUNT!r}: {out.strip()}"
            )
        # U7: an added account chooses its own passphrase before it can log
        # in (the greeter's first-passphrase screen; here, from the host).
        _logout()
        out = accounts_ctl(
            f"first-passphrase {SECOND_ACCOUNT} '{SECOND_TEMPORARY}' '{SECOND_PASSPHRASE}'"
        )
        if "recovery key" not in out:
            raise DeviceError(
                f"{SECOND_ACCOUNT!r} could not choose its passphrase: {out.strip()}"
            )
    _logout()
    out = accounts_ctl(f"login {SECOND_ACCOUNT} '{SECOND_PASSPHRASE}'")
    if "logged in" not in out:
        raise DeviceError(f"could not log in {SECOND_ACCOUNT!r}: {out.strip()}")


def add_second_account():
    """U7: the second account, freshly added by the harness's admin with a
    temporary passphrase only, as Settings > Accounts adds one: its first
    login is the greeter's to do."""
    remove_second_account()
    out = accounts_ctl(
        f"create {SECOND_ACCOUNT} standard '{SECOND_TEMPORARY}' '{GOLDEN_PASSPHRASE}'"
    )
    if "temporary passphrase" not in out:
        raise DeviceError(f"could not add {SECOND_ACCOUNT!r}: {out.strip()}")


def switch_to_harness_account():
    """U6: log the harness's own account in again, whoever is logged in."""
    state = accounts_ctl("state").strip()
    names = {
        a[0]: a[2]
        for a in (
            l.split(maxsplit=2) for l in accounts_ctl("list").splitlines()
        )
        if len(a) == 3
    }
    if (
        state.startswith("active")
        and names.get(state.split()[-1]) == GOLDEN_ACCOUNT
    ):
        return
    _logout()
    ensure_logged_in()


def remove_second_account():
    """U6: back to the harness's account, and the second account gone."""
    switch_to_harness_account()
    if SECOND_ACCOUNT in accounts_ctl("list"):
        out = accounts_ctl(f"remove {SECOND_ACCOUNT} '{GOLDEN_PASSPHRASE}'")
        if SECOND_ACCOUNT in accounts_ctl("list"):
            raise DeviceError(
                f"could not remove {SECOND_ACCOUNT!r}: {out.strip()}"
            )


def remove_window_states():
    """U6: forget every remembered window position of the logged-in
    account. The WM re-reads a file someone else changed (A19)."""
    if accounts_ctl("state").strip().startswith(("active", "locked")):
        accounts_ctl(f"rm {WINDOW_STATES}")


def fresh_user_state(relog=True):
    """U6: clear the harness account's per-user state and log it in again,
    so every system component reloads it (they load at login). `relog=False`
    when a session restart follows, which logs in anyway."""
    ensure_logged_in()
    for path in USER_STATE_FILES:
        accounts_ctl(f"rm {path}")
    if not relog:
        return
    out = accounts_ctl("logout --force")
    if "logged out" not in out:
        raise DeviceError(
            f"could not log out to reload per-user state: {out.strip()}"
        )
    ensure_logged_in()


def files_ctl(args):
    """S2: one `files-ctl <args>` command (`put`, `cat`, `ls`, `open-with`);
    returns its output. Each word quoted for the device shell."""
    words = " ".join(shlex.quote(w) for w in shlex.split(args))
    out = explore(FILES_CTL_MONIKER, FILES_CTL_TOOLS, f"files-ctl {words}")
    # `ffx component explore` prints the moniker first; the tool's output is
    # the rest.
    return "".join(
        l
        for l in out.splitlines(keepends=True)
        if not l.startswith("Moniker: ")
    )


def element_sees(name, path):
    """P7: whether the element `name` has a directory at `path` in its own
    namespace (a granted folder), not merely a name that cannot be opened
    (an optional route with no grant)."""
    proc = _ffx(
        [
            "component",
            "explore",
            f"{USER_LAYER_MONIKER}/elements:{name}",
            "-l",
            "namespace",
            "-c",
            f"ls {shlex.quote(path)}",
        ],
        check=False,
    )
    return proc.returncode == 0 and "cannot" not in (proc.stdout + proc.stderr)


STORE_CTL_MONIKER = f"{SESSION_MONIKER}/camellia_store_ctl"
STORE_CTL_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_store_ctl"


def store_ctl(args):
    """P6: one `store-ctl <args>` command; returns its output, a refusal's
    included (a check offline is one, and a scenario asserts on it)."""
    out = explore(
        STORE_CTL_MONIKER, STORE_CTL_TOOLS, f"store-ctl {args}", check=False
    )
    return "".join(
        l
        for l in out.splitlines(keepends=True)
        if not l.startswith("Moniker: ")
    )


def settings_set(fragment):
    """`ConfigManager.Set`: merge a RON fragment over the live overrides.

    Live, unlike the file the harness installs at borrow time -- the provider
    reads its store only at start. A `shell_surface` change is a live
    Launch/Stop in the WM (E1), which is what a scenario that needs the
    panel relies on.
    """
    explore(
        SETTINGS_CTL_MONIKER,
        SETTINGS_CTL_TOOLS,
        f"settings-ctl config set {shlex.quote(fragment)}",
    )


def settings_cli(args):
    """S4: one `settings-ctl <args>` command (e.g. `assoc clear text/plain`)."""
    words = " ".join(shlex.quote(w) for w in args.split())
    return explore(
        SETTINGS_CTL_MONIKER, SETTINGS_CTL_TOOLS, f"settings-ctl {words}"
    )


def settings_show():
    """U6: the effective configuration, as the logged-in account sees it."""
    return explore(
        SETTINGS_CTL_MONIKER, SETTINGS_CTL_TOOLS, "settings-ctl config show"
    )


def settings_theme(args):
    """C13: one `settings-ctl theme <args>` command (a mode switch, a desktop
    colour, a shadow). Live; the harness's theme store is restored at the end
    of the run, but a scenario that changes it must undo that in teardown."""
    # Each word quoted: the device runs `-c` through a shell, where the `#`
    # of a colour would start a comment.
    words = " ".join(shlex.quote(w) for w in shlex.split(args))
    explore(
        SETTINGS_CTL_MONIKER, SETTINGS_CTL_TOOLS, f"settings-ctl theme {words}"
    )


def notify(args):
    """Post a notification through `notify-ctl notify <args>`; returns its id."""
    out = explore(
        NOTIFY_CTL_MONIKER, NOTIFY_CTL_TOOLS, f"notify-ctl notify {args}"
    )
    for line in out.splitlines():
        if line.startswith("posted #"):
            return int(line[len("posted #") :])
    raise DeviceError(f"notify-ctl did not post: {out.strip()}")


def wm_ctl(command):
    """A `camellia.window.WindowManager` verb (`show launcher`, `activate 3`)."""
    return explore(WM_CTL_MONIKER, WM_CTL_TOOLS, f"wm-ctl {command}")


def notify_ctl(command):
    """Any other `notify-ctl` verb (`dismiss <id>`, `clear`, `dnd off`)."""
    return explore(
        NOTIFY_CTL_MONIKER, NOTIFY_CTL_TOOLS, f"notify-ctl {command}"
    )


def presents_total():
    """The WM's cumulative present count (B7 Inspect), as the settle signal."""
    selector = f"{WM_MONIKER.replace(':', chr(92) + ':')}:root/present_pipeline:presents_total"
    proc = _ffx(["--machine", "json", "inspect", "show", selector])
    try:
        payload = json.loads(proc.stdout)[0]["payload"]["root"]
        return payload["present_pipeline"]["presents_total"]
    except (json.JSONDecodeError, KeyError, IndexError) as exc:
        raise DeviceError(f"could not read presents_total: {exc}") from exc


def settle(quiet_for=1.2, timeout=90.0):
    """Block until the WM stops presenting -- a cheap first gate, not a proof.

    This is the A10 idle property used as a synchronisation primitive: a WM that
    has finished its own work stops presenting. It is kept because it is cheap
    and lets the WM finish before we start paying ~2.7 s per screenshot.

    **It is never the whole answer.** It says "the WM has stopped", which only
    means "done" once you already know the thing you are waiting for has
    started -- and a counter that has not moved *yet* is indistinguishable from
    one that has finished. Every
    caller needs its own liveness precondition: `session_restart` waits for the
    first present, `wait_for_tiles` waits for the window to exist, and
    `screenshot_stable` compares pixels. See the design doc, sections 9.3 and
    9.5.

    **Caveat, from A11:** a focused `text_input` blinks its caret forever, so
    presents never freeze. No scenario may end its staging with a text field
    focused.

    Quiet is measured in time, not reads, as in `screenshot_stable`: how long a
    read takes must not decide how long the WM has to stay quiet.
    """
    deadline = time.monotonic() + timeout
    last, since = None, 0.0
    while time.monotonic() < deadline:
        now = time.monotonic()
        current = presents_total()
        if current != last:
            last, since = current, time.monotonic()
        elif now - since >= quiet_for:
            return current
    raise DeviceError(
        f"scene never settled: presents_total still moving after {timeout}s "
        f"(last {last}). A focused text field will do this -- see B8 section 2."
    )


def session_add(url, name=None):
    """Launch an element into the running session."""
    args = ["session", "add", url]
    if name:
        args += ["--name", name]
    _ffx(args)


def session_remove(name):
    """Remove a named element; already-gone is not an error."""
    _ffx(["session", "remove", name], check=False)


# Input: T1's `wm-ctl input` (a virtual keyboard and mouse through
# `core/ui/input-helper`, which T0 put in the product) is driven from
# `waits.run_input`, which also waits until the WM has handled it. Before T0
# nothing here could synthesise input at all, which is what kept snap/maximize
# scenarios out of B8 (design doc section 9.14).


def window_counts():
    """The WM's `root/windows` node: tiles, floating, tiled, minimized, ...

    Used as a staging precondition (an empty desktop before a scenario) and as
    a post-condition (the expected window count after launching). `chrome_tiles`
    under `root/render` is the companion that proves C6 suppression -- a CSD
    scenario should show fewer chrome tiles than tiles.
    """
    selector = f"{WM_MONIKER.replace(':', chr(92) + ':')}:root/windows"
    proc = _ffx(["--machine", "json", "inspect", "show", selector])
    try:
        return json.loads(proc.stdout)[0]["payload"]["root"]["windows"]
    except (json.JSONDecodeError, KeyError, IndexError) as exc:
        raise DeviceError(f"could not read window counts: {exc}") from exc


def render_counts():
    """The WM's `root/render` node, for counter-based assertions."""
    selector = f"{WM_MONIKER.replace(':', chr(92) + ':')}:root/render"
    proc = _ffx(["--machine", "json", "inspect", "show", selector])
    try:
        return json.loads(proc.stdout)[0]["payload"]["root"]["render"]
    except (json.JSONDecodeError, KeyError, IndexError) as exc:
        raise DeviceError(f"could not read render counts: {exc}") from exc


def destroy_stray_elements():
    """Destroy every element in the user layer's `elements:` and (S3.2, the
    Files app) `files_app:` collections.

    A last-resort desktop reset for `--reset`. Elements launched without
    `--name` get a random one, so `ffx session remove` cannot reach them; the
    collection moniker can.

    Note this is *not* how scenarios tear down -- they use `session_remove`
    with names they chose. This exists because an operator who has been
    clicking around by hand has no other way to get back to an empty desktop.
    """
    proc = _ffx(["component", "list"])
    prefixes = (
        f"{USER_LAYER_MONIKER}/elements:",
        f"{USER_LAYER_MONIKER}/files_app:",
    )
    monikers = [
        line.strip()
        for line in proc.stdout.splitlines()
        if line.strip().startswith(prefixes)
    ]
    for moniker in monikers:
        _ffx(["component", "destroy", moniker], check=False)
    return monikers


def session_restart(settle_timeout=90.0):
    """Restart the session component, and wait for the WM to come back.

    G3: the settings provider reads its override store at start and the WM
    takes its scale at bring-up (startup-only, G1), so writing the harness's
    store is not enough on its own -- a restart is what makes it live. (Before
    G3 the reason was different: the WM polled `/data/camellia.toml` only from
    `keyboard.rs::process_key_event`, design doc section 9.9, which G3 retired.)

    Note `ffx session --help` lists only `add`; `restart`, `remove`, `launch`
    and `show` all exist and work, and the missing help is a subtool-discovery
    quirk.
    """
    _ffx(["session", "restart"], timeout=DEFAULT_TIMEOUT)
    deadline = time.time() + settle_timeout
    while time.time() < deadline:
        try:
            # Inspect being up is not enough, and neither is `settle`:
            # `presents_total` starts at 0 after a restart and **settle cannot
            # tell "finished" from "not started"** -- three consecutive reads of
            # zero look exactly like an idle desktop. Waiting for the WM's first
            # present is what distinguishes them. Without this the harness
            # captured a stable, unpainted screen and every crop failed with a
            # delta of 255.
            if presents_total() >= 1:
                break
        except DeviceError:
            pass
        time.sleep(2)
    else:
        raise DeviceError(
            "the WM never presented after `ffx session restart` -- it may have "
            "failed to start; check `ffx log --filter camellia_wm`."
        )
    # U4: a restarted session has nobody logged in.
    ensure_logged_in()


def launches_while_ending():
    """H7 §9: the shell surfaces the window manager launched after the last
    session began to end (its accounts daemon went first) and before the next
    window manager started. None is right: a child created then can hang the
    teardown."""
    log = _ffx(["log", "--filter", "camellia_wm", "dump"], timeout=60)
    return ending_launches(log.stdout.splitlines())


def ending_launches(lines):
    """[`launches_while_ending`] over the log's lines."""
    ends = [i for i, l in enumerate(lines) if "Session.WatchState ended" in l]
    if not ends:
        raise DeviceError("the log shows no session ending")
    launched = []
    for line in lines[ends[-1] :]:
        if "CamelliaWM starting" in line:
            break
        if "launching shell surface" in line:
            launched.append(line.strip())
    return launched


def wait_for_tiles(expected, timeout=60.0):
    """Block until the WM reports exactly `expected` windows.

    `settle` is not a substitute. Launching an element is asynchronous across
    `element_manager`, the client's own startup and `ChildViewWatcher`
    resolving, and for part of that time the WM has nothing to present -- so
    `presents_total` sits frozen and `settle` returns immediately, before the
    window exists. Waiting for the count itself is the only honest check.

    This is the same trap as `session_restart`'s (see its comment) and as the
    settle-vs-client-repaint finding in design doc section 9.3: a quiescence
    signal never proves that the thing you are waiting for has *started*.
    """
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        last = window_counts().get("tiles", 0)
        if last == expected:
            return last
        time.sleep(1)
    raise DeviceError(
        f"expected {expected} window(s) but the WM reports {last} after "
        f"{timeout}s. Check `ffx log` and that `fx serve` is running."
    )
