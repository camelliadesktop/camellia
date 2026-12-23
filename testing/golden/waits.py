# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""T2: deterministic waits on what the window manager has done.

Every wait here polls the WM's own Inspect tree until a condition holds and
fails, naming the condition and the last value seen, when a timeout passes.
There are **no fixed sleeps**: each poll is one `ffx inspect` round trip, and
that is the only pacing. The facts waited on are written by the WM once it
has *handled* an event (design doc `t2_t3_waits_and_scenarios.md` section 2):

    root/input/mouse_x, mouse_y, mouse_buttons   last mouse sample handled
    root/input/keys_processed_total              key events handled
    root/render/transitions_active               D2 transitions in flight
    root/windows/by_id/<id>/...                  app_id, state, focused,
                                                 workspace, visible, x y w h

`run_input` ties it together: it runs a `wm-ctl input` script, reads the
`expect ...` line the tool prints (what the WM should show once the script has
been handled), and waits for exactly that, then for motion to end. A test
built from these never asks "has it been long enough".

Pure stdlib, like the rest of the harness.
"""

import json
import re
import shlex
import time

import device

DEFAULT_TIMEOUT = 20.0

INPUT_MONIKER = "core/ui"
INPUT_TOOLS = "fuchsia-pkg://fuchsia.com/camellia_wm_ctl"

# The cursor is clamped to [0, size] *inclusive* (T1 design doc section 0.5).
DISPLAY = (1920, 1080)

_EXPECT = re.compile(r"^expect mouse=(\S+) buttons=(0x[0-9a-f]+) keys=(\d+)$")


class WaitTimeout(device.DeviceError):
    """A condition did not hold within its timeout."""


def tree_of(moniker):
    """A component's whole Inspect payload, `root` and below, in one call."""
    selector = f"{moniker.replace(':', chr(92) + ':')}:root"
    proc = device._ffx(["--machine", "json", "inspect", "show", selector])
    try:
        return merge_roots(json.loads(proc.stdout))
    except (json.JSONDecodeError, KeyError, IndexError, TypeError) as exc:
        raise device.DeviceError(
            f"could not read {moniker}'s Inspect tree: {exc}"
        ) from exc


def merge_roots(entries):
    """Every `root` `ffx inspect show` returned for one moniker, as one tree.

    A component can publish more than one tree: BR1's browser hands Chromium
    its own `/svc`, so Chromium's tree (`fuchsia.inspect.InspectSink`) is
    filed under the browser's moniker too, in no fixed order. The first
    tree's keys win a clash. An empty answer is an error, as before."""
    if not entries:
        raise IndexError("no Inspect tree")
    merged = {}
    for entry in entries:
        root = (entry.get("payload") or {}).get("root") or {}
        for key, value in root.items():
            merged.setdefault(key, value)
    return merged


def wm_tree():
    """The WM's whole Inspect payload, `root` and below, in one call."""
    return tree_of(device.WM_MONIKER)


def element_moniker(name):
    """The moniker of an element launched with `ffx session add --name`."""
    return f"{device.USER_LAYER_MONIKER}/elements:{name}"


def shell_moniker(name):
    """K9: the moniker of a shell surface the WM launched into its `shell`
    collection, by child name (the URL's component name, `camellia_bg`). U5:
    `collection:name` names one in another collection (`greeter:greeter`)."""
    if ":" in name:
        return f"{device.WM_MONIKER}/{name}"
    return f"{device.WM_MONIKER}/shell:{name}"


def lookup(tree, path):
    """`tree["a"]["b"]` for `path = "a/b"`; None if any step is missing."""
    node = tree
    for part in path.split("/"):
        if not isinstance(node, dict) or part not in node:
            return None
        node = node[part]
    return node


def lookup_all(tree, path):
    """Every value at `path`, where a `*` segment matches any child -- for a
    client's per-window nodes (`windows/<koid>/...`), whose koid a scenario
    cannot know. A path with no `*` gives at most one value."""
    nodes = [tree]
    for part in path.split("/"):
        nxt = []
        for node in nodes:
            if not isinstance(node, dict):
                continue
            if part == "*":
                nxt.extend(node.values())
            elif part in node:
                nxt.append(node[part])
        nodes = nxt
    return nodes


def windows(tree):
    """`{id: fields}` from `root/windows/by_id`, ids as ints."""
    by_id = lookup(tree, "windows/by_id") or {}
    return {int(k): v for k, v in by_id.items()}


def wait_until(predicate, describe, timeout=DEFAULT_TIMEOUT, read=None):
    """Poll `predicate(tree)` until it returns a truthy value, and return it.

    `describe(tree)` explains the last tree seen when the wait fails, so a
    timeout says *what* was wrong, not just that something was. `read` is
    where the tree comes from (default: the WM's).
    """
    deadline = time.monotonic() + timeout
    tree = None
    while True:
        try:
            tree = (read or wm_tree)()
        except device.DeviceError:
            # A component that has just (re)started publishes its tree a
            # moment later (U4: the shell relaunches at login and logout).
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.25)
            continue
        result = predicate(tree)
        if result:
            return result
        if time.monotonic() >= deadline:
            raise WaitTimeout(
                f"timed out after {timeout:.0f}s waiting for {describe(tree)}"
            )


def match_window(fields, want, marks=None, window_id=None):
    """Whether one window's Inspect fields satisfy `want`.

    `want` keys: `app` (app_id), `state`, `focused`, `workspace`, `visible`,
    `x`, `y`, `w`, `h` (exact), and `rect` = [x, y, w, h] (exact) or
    `near` = [x, y, w, h, tolerance] (each within tolerance). Booleans may be
    written as true/false.
    """
    for key, value in want.items():
        if key in ("mark", "moved", "resized", "moved_near"):
            continue  # handled below, against the mark's recorded rect
        if key == "placed":
            # U6: `placed = [mark, dx, dy]` -- at the marked window's recorded
            # top-left plus (dx, dy), whichever window this is (a relaunched
            # app's window has a new id).
            name, dx, dy = value
            mark = (marks or {}).get(name)
            if mark is None:
                raise device.DeviceError(f"no window marked {name!r}")
            x, y, _, _ = mark["rect"]
            if (fields.get("x"), fields.get("y")) != (x + dx, y + dy):
                return False
            continue
        if key == "app":
            if fields.get("app_id") != value:
                return False
        elif key == "rect":
            if [fields.get(k) for k in ("x", "y", "w", "h")] != list(value):
                return False
        elif key == "near":
            *rect, tol = value
            got = [fields.get(k) for k in ("x", "y", "w", "h")]
            if any(g is None or abs(g - r) > tol for g, r in zip(got, rect)):
                return False
        else:
            if isinstance(value, bool):
                value = int(value)
            if fields.get(key) != value:
                return False
    if "mark" in want:
        mark = (marks or {}).get(want["mark"])
        if mark is None:
            raise device.DeviceError(f"no window marked {want['mark']!r}")
        if window_id != mark["id"]:
            return False
        x, y, w, h = mark["rect"]
        dx, dy = want.get("moved", (0, 0)) if "moved" in want else (None, None)
        dw, dh = (
            want.get("resized", (0, 0)) if "resized" in want else (None, None)
        )
        if dx is not None and (fields.get("x"), fields.get("y")) != (
            x + dx,
            y + dy,
        ):
            return False
        if dw is not None and (fields.get("w"), fields.get("h")) != (
            w + dw,
            h + dh,
        ):
            return False
        if "moved_near" in want:
            ndx, ndy, tol = want["moved_near"]
            if (
                abs(fields.get("x") - (x + ndx)) > tol
                or abs(fields.get("y") - (y + ndy)) > tol
            ):
                return False
    elif any(k in want for k in ("moved", "resized", "moved_near")):
        raise device.DeviceError("`moved`/`resized`/`moved_near` need a `mark`")
    return True


def find_windows(tree, want, marks=None):
    return [
        (i, f)
        for i, f in sorted(windows(tree).items())
        if match_window(f, want, marks, i)
    ]


def wait_window(want, count=1, timeout=DEFAULT_TIMEOUT, marks=None):
    """Wait until exactly `count` windows match `want`; return the matches.

    Returns the (possibly empty) list -- wrapped so that "zero windows match,
    as wanted" is not mistaken for "not yet".
    """

    def ok(tree):
        found = find_windows(tree, want, marks)
        return (found,) if len(found) == count else None

    def why(tree):
        return f"{count} window(s) matching {want}; windows are {windows(tree)}"

    return wait_until(ok, why, timeout)[0]


def mark_window(want, marks, name, timeout=DEFAULT_TIMEOUT):
    """Record the one window matching `want` as `name`: its id and its rect
    now. Later steps say where things are *relative to it* (`at`, `moved`,
    `resized`), so a scenario does not depend on where A2's cascade or the BSP
    tree happened to put it."""
    ((window_id, f),) = wait_window(want, count=1, timeout=timeout, marks=marks)
    marks[name] = {"id": window_id, "rect": (f["x"], f["y"], f["w"], f["h"])}
    return marks[name]


def mark_origin(name, marks):
    """The marked window's current top-left, read live."""
    return mark_rect(name, marks)[:2]


def mark_rect(name, marks):
    """C12: the marked window's current `(x, y, w, h)`, read live."""
    mark = marks.get(name)
    if mark is None:
        raise device.DeviceError(f"no window marked {name!r}")
    fields = windows(wm_tree()).get(mark["id"])
    if fields is None:
        raise device.DeviceError(f"the window marked {name!r} has gone")
    return fields["x"], fields["y"], fields["w"], fields["h"]


def window_rect(tree, want):
    """The `(x, y, w, h)` of the one window matching `want`."""
    found = find_windows(tree, want)
    if len(found) != 1:
        raise device.DeviceError(
            f"expected one window matching {want}, found {len(found)}"
        )
    f = found[0][1]
    return f["x"], f["y"], f["w"], f["h"]


def wait_value(path, equals, timeout=DEFAULT_TIMEOUT, moniker=None):
    """Wait until the Inspect value at `path` (under `root`) equals `equals`.

    `moniker` reads another component's tree (an element's, say) instead of
    the WM's. A `*` in `path` means every match must equal `equals`, and
    there must be at least one."""

    def ok(t):
        if "*" in path:
            got = lookup_all(t, path)
            return (bool(got) and all(v == equals for v in got)) or None
        return lookup(t, path) == equals or None

    def why(t):
        got = lookup_all(t, path) if "*" in path else lookup(t, path)
        return f"{moniker or 'WM'}: {path} == {equals!r} (it is {got!r})"

    if moniker is None:
        return wait_until(ok, why, timeout)
    return wait_until(ok, why, timeout, read=lambda: tree_of(moniker))


def at_most(value, limit):
    """DEBT19: whether an Inspect value is a number no greater than `limit`.
    A missing value (None) or a string never is."""
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and value <= limit
    )


def wait_at_most(path, limit, timeout=DEFAULT_TIMEOUT, moniker=None):
    """DEBT19: wait until the number at `path` is at most `limit` -- an app's
    CPU over the System Monitor's sample window, which a spinning app never
    gets down to. `moniker` reads another component's tree."""
    return wait_until(
        lambda t: at_most(lookup(t, path), limit) or None,
        lambda t: f"{moniker or 'WM'}: {path} <= {limit!r} (it is {lookup(t, path)!r})",
        timeout,
        read=(lambda: tree_of(moniker)) if moniker else None,
    )


def matches_text(value, contains="", excludes=None):
    """E6: whether a string value contains `contains` and, when given, not
    `excludes` -- "the pointer is on a window, and not on the surface"."""
    text = str(value or "")
    return contains in text and (excludes is None or excludes not in text)


def wait_contains(
    path, text, timeout=DEFAULT_TIMEOUT, excludes=None, moniker=None
):
    """Wait until the string at `path` contains `text` (and, E6, not
    `excludes`). `moniker` reads another component's tree (F9)."""
    unless = f" and not {excludes!r}" if excludes is not None else ""
    return wait_until(
        lambda t: matches_text(lookup(t, path), text, excludes) or None,
        lambda t: f"{moniker or 'WM'}: {path} to contain {text!r}{unless} (it is {lookup(t, path)!r})",
        timeout,
        read=(lambda: tree_of(moniker)) if moniker else None,
    )


def wait_still(timeout=DEFAULT_TIMEOUT):
    """Wait until no D2 transition is in flight."""
    return wait_value("render/transitions_active", 0, timeout)


def keys_processed(tree=None):
    return lookup(tree or wm_tree(), "input/keys_processed_total") or 0


def parse_expect(output):
    """The `expect ...` line `wm-ctl input` prints last, as a dict."""
    for line in reversed(output.strip().splitlines()):
        m = _EXPECT.match(line.strip())
        if m:
            mouse, buttons, keys = m.groups()
            pointer = None
            if mouse not in ("-", "?"):
                x, y = (int(v) for v in mouse.split(","))
                pointer = (
                    min(max(x, 0), DISPLAY[0]),
                    min(max(y, 0), DISPLAY[1]),
                )
            return {
                "mouse": mouse != "-",
                "pointer": pointer,
                "buttons": int(buttons, 16),
                "keys": int(keys),
            }
    raise device.DeviceError(f"wm-ctl input printed no expect line:\n{output}")


def run_input(script, timeout=DEFAULT_TIMEOUT, mod=None):
    """Run a `wm-ctl input` script and wait until the WM has handled all of it.

    Handled means: the WM's last mouse sample is the script's final position
    with the final buttons, its key counter has advanced by the number of key
    events the script sent, and no transition is running. Returns the parsed
    expectation.
    """
    before = keys_processed()
    flags = f"--mod {mod} " if mod else ""
    out = device._ffx(
        [
            "component",
            "explore",
            INPUT_MONIKER,
            "--tools",
            INPUT_TOOLS,
            "-c",
            f"wm-ctl input {flags}{shlex.quote(script)}",
        ],
    ).stdout
    want = parse_expect(out)

    def done(tree):
        if lookup(tree, "input/keys_processed_total") < before + want["keys"]:
            return None
        if want["pointer"] is not None:
            got = (lookup(tree, "input/mouse_x"), lookup(tree, "input/mouse_y"))
            if (
                got != want["pointer"]
                or lookup(tree, "input/mouse_buttons") != want["buttons"]
            ):
                return None
        if lookup(tree, "render/transitions_active") != 0:
            return None
        return True

    def why(tree):
        return (
            f"`{script}` to be handled: want keys >= {before + want['keys']}, "
            f"pointer {want['pointer']} buttons {want['buttons']:#x}, no transitions; "
            f"WM has keys={lookup(tree, 'input/keys_processed_total')} "
            f"pointer=({lookup(tree, 'input/mouse_x')}, {lookup(tree, 'input/mouse_y')}) "
            f"buttons={lookup(tree, 'input/mouse_buttons')} "
            f"transitions={lookup(tree, 'render/transitions_active')}"
        )

    wait_until(done, why, timeout)
    return want
