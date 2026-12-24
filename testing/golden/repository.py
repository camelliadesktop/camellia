# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""F8: a throwaway package repository for the scenarios that install from
the Store (`repository = true`; opt-in: `golden_test.py --repository`,
`run_all.py --only repository`).

The device fetches Camellia's apps from `camelliadesktop.org`. Until that is
hosted (P0c) nothing serves it, so these scenarios bring their own: a
repository in the build directory with **its own fresh keys** (never the
real trust root, camellia_store/README.md "Publishing"), the packages they
install and the catalogue published from this build, served on its own port
and registered on the device under both of Camellia's names. Idempotent:
re-publishing is harmless, a running server is replaced, and the device's
registration is renewed (an emulator restart forgets it).
"""

import os
import subprocess
import time

import device

NAME = "camellia-test"
ADDRESS = "[::]:8084"
ALIASES = ("camelliadesktop.org", "staging.camelliadesktop.org")

# What the repository scenarios install, and the catalogue that lists them
# (always from the same build: it names their hashes).
PACKAGES = (
    "obj/src/camellia/camellia_template_example/camellia_template_example/package_manifest.json",
    "obj/src/camellia/camellia_test_applet/camellia_test_applet/package_manifest.json",
    "obj/src/camellia/camellia_test_applet/camellia_test_applet_hang/package_manifest.json",
    "obj/src/camellia/camellia_test_applet/camellia_test_applet_wide_a/package_manifest.json",
    "obj/src/camellia/camellia_test_applet/camellia_test_applet_wide_b/package_manifest.json",
    "obj/src/camellia/camellia_test_applet/camellia_test_applet_wide_c/package_manifest.json",
    "obj/src/camellia/camellia_catalog/catalog/package_manifest.json",
)


# Set once `ensure` has served and registered it, so the run releases it.
IN_USE = False


class RepositoryError(Exception):
    pass


def build_dir():
    fuchsia = os.environ.get("FUCHSIA_DIR") or os.path.abspath(
        os.path.join(os.path.dirname(__file__), "..", "..", "..", "..")
    )
    with open(
        os.path.join(fuchsia, ".fx-build-dir"), encoding="utf-8"
    ) as handle:
        return os.path.join(fuchsia, handle.read().strip())


def _run(args, cwd, timeout=300):
    proc = subprocess.run(
        args, cwd=cwd, capture_output=True, text=True, timeout=timeout
    )
    if proc.returncode != 0:
        raise RepositoryError(
            f"{' '.join(args[:4])}...: {proc.stderr.strip() or proc.stdout.strip()}"
        )
    return proc.stdout


def _serving():
    """Whether ffx lists our server as running."""
    proc = subprocess.run(
        ["ffx", "repository", "server", "list"],
        capture_output=True,
        text=True,
        timeout=60,
    )
    return any(
        line.split() and line.split()[0] == NAME
        for line in proc.stdout.splitlines()
    )


def _wait(want, what):
    """`--background` returns at once and a server that cannot bind dies
    unreported: poll until ffx lists it (or no longer does)."""
    for _ in range(40):
        if _serving() == want:
            return
        time.sleep(0.5)
    raise RepositoryError(f"the repository server {what}")


def ensure():
    """Create (once), publish, serve and register the test repository."""
    out = build_dir()
    repo = os.path.join(out, "camellia_test_repo")
    if not os.path.isfile(os.path.join(repo, "keys", "root.json")):
        _run(["ffx", "repository", "create", repo], cwd=out)
    publish = [
        "ffx",
        "repository",
        "publish",
        "--trusted-keys",
        os.path.join(repo, "keys"),
    ]
    for manifest in PACKAGES:
        if not os.path.isfile(os.path.join(out, manifest)):
            raise RepositoryError(f"{manifest} is not built (fx build)")
        publish += ["--package", manifest]
    _run(publish + [repo], cwd=out)
    if _serving():
        subprocess.run(
            ["ffx", "repository", "server", "stop", NAME],
            capture_output=True,
            timeout=60,
        )
        _wait(False, "did not stop")
    start = [
        "ffx",
        "-t",
        device.target(),
        "repository",
        "server",
        "start",
        "--background",
        "--address",
        ADDRESS,
        "--repository",
        NAME,
        "--repo-path",
        repo,
        "--trusted-root",
        os.path.join(repo, "repository", "1.root.json"),
    ]
    for alias in ALIASES:
        start += ["--alias", alias]
    _run(start, cwd=out, timeout=120)
    _wait(True, f"did not start on {ADDRESS} (is the port in use?)")
    register = [
        "ffx",
        "-t",
        device.target(),
        "target",
        "repository",
        "register",
        "-r",
        NAME,
    ]
    for alias in ALIASES:
        register += ["--alias", alias]
    _run(register, cwd=out, timeout=120)
    print(
        f"  repository {NAME} published, served on {ADDRESS} and registered as {', '.join(ALIASES)}"
    )


def release():
    """Deregister it from the device and stop its server: the default run's
    scenarios expect no repository (a catalogue refresh fails)."""
    subprocess.run(
        [
            "ffx",
            "-t",
            device.target(),
            "target",
            "repository",
            "deregister",
            "-r",
            NAME,
        ],
        capture_output=True,
        timeout=120,
    )
    subprocess.run(
        ["ffx", "repository", "server", "stop", NAME],
        capture_output=True,
        timeout=60,
    )
    print(f"  repository {NAME} deregistered and stopped")
