#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""T6: one command for every Camellia test, with one summary.

    python3 src/camellia/testing/run_all.py               # everything
    python3 src/camellia/testing/run_all.py --only unit   # a subset
    python3 src/camellia/testing/run_all.py --golden-repeat 3
    python3 src/camellia/testing/run_all.py --only matrix   # C12, opt-in

Stages, in order (design doc t5a_t6_t7_commands_one_command_debt.md
section 3):

  host     the harness's own unit tests (golden/test_golden.py, which also
           checks every scenario's step kinds, and test_run_all.py), the
           tools' tests, and the format check (tools/format.py --check:
           every source in Fuchsia's style, STYLE.md), on the host. S3.6: neither had a runner, and one had
           been failing unseen since H7.
  build    the device runs this tree: the merkle root of every checked
           component on the device equals the one the build wrote. Catches
           CLAUDE.md's stale-build trap (`fx build //src/camellia` does not
           reach a base package until the emulator restarts).
  unit     `fx test //src/camellia`: every unit-test package and the
           hermetic e2e tests (T4/T5a).
  golden   `golden_test.py --reset`: B8's goldens and T3's scenarios. Its
           "not authoritative" warning counts as a failure.
  matrix   `golden_test.py --matrix --reset`: C12's scale matrix, the
           Camellia themes at 1.0 / 1.35 / 2.0 (a session restart each).
           **Opt-in**: not in the default set; `--only matrix`, or add it
           (`--only build,unit,golden,matrix`). Run it before committing a
           change to chrome, themes or scale.
  gpu      `golden_test.py --gpu --reset`: W3-W5's GPU scenarios, which
           draw on FEMU's software Vulkan (SwiftShader via gfxstream). Its
           host side can abort the whole emulator when a Vulkan client
           tears down, so they are **opt-in**: `--only gpu`, run before
           committing a change to the GPU path (wgpu_fuchsia, gpu.rs, the
           iced_wgpu hook).
  repository `golden_test.py --repository --reset`: F8's scenarios that
           install from the Store. They need a served repository, so this
           sets up a throwaway one (fresh keys in the build directory,
           `golden/repository.py`) and registers it on the device.
           **Opt-in**: `--only repository`.

Each stage drives the existing tool as a subprocess and reads its summary
line; no test logic lives here. A stage that fails is reported and the next
one still runs (except after `build`, whose failure makes the rest
meaningless). Exit status 0 only when every selected stage passed.

Pure stdlib, like the golden harness.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
CAMELLIA = os.path.dirname(HERE)
FUCHSIA_DIR = os.environ.get("FUCHSIA_DIR") or os.path.dirname(
    os.path.dirname(CAMELLIA)
)
GOLDEN = os.path.join(HERE, "golden", "golden_test.py")

STAGES = ("host", "build", "unit", "golden", "matrix", "gpu", "repository")
# C12: the matrix is opt-in, so the default one-command run stays short.
DEFAULT_STAGES = ("host", "build", "unit", "golden")

# (component moniker on the device, package manifest under the build dir).
# The harness's own host tests (the `host` stage), next to this file.
HOST_TESTS = [
    os.path.join(HERE, "golden", "test_golden.py"),
    os.path.join(HERE, "test_run_all.py"),
    # W3a: the generated gpu builds of the cosmic stack are current.
    os.path.join(HERE, "..", "tools", "test_gen_render_variants.py"),
    # DEBT6: format.py's file selection.
    os.path.join(HERE, "..", "tools", "test_format.py"),
    # N2: the translation catalogues parse and match their English.
    os.path.join(HERE, "..", "tools", "test_check_catalogues.py"),
    # T-APP: the example app is what tools/new_app.py makes.
    os.path.join(HERE, "..", "tools", "test_new_app.py"),
    # H0d B1: the appliance builder's version, commands and boot verdict.
    os.path.join(HERE, "..", "appliance", "test_build_appliance.py"),
    # H0d B1-B6: the appliance's QEMU tests (boot and session verdicts).
    os.path.join(HERE, "..", "appliance", "test_vm_tests.py"),
    # H0d B2: the appliance launcher's GPU, size, power key and command.
    os.path.join(HERE, "..", "appliance", "test_camellia_launch.py"),
    # H0d B3: the appliance's camellia-data plan (keep, copy, too small).
    os.path.join(HERE, "..", "appliance", "test_camellia_data.py"),
    # H0d B5: the appliance's network prompt (online, ask, no card).
    os.path.join(HERE, "..", "appliance", "test_camellia_network.py"),
    # H0d §4.4: the host Vulkan layer's memory-type rewrite (needs gcc).
    os.path.join(
        HERE, "..", "tools", "aemu_host_layer", "test_aemu_host_layer.py"
    ),
]

# DEBT6: every Camellia source in Fuchsia's style (STYLE.md).
FORMAT_CHECK = os.path.join(HERE, "..", "tools", "format.py")

# The WM is the one that matters: every chrome, input and layout change is
# in it, and it is in base, so it is the binary the trap leaves stale.
CHECKED = [
    (
        "core/session-manager/session:session/camellia_wm",
        "obj/src/camellia/camellia_wm/camellia_wm_pkg/package_manifest.json",
    ),
]

_FX_TEST_SUMMARY = re.compile(r"RAN: (\d+) \| PASSED: (\d+) \| FAILED: (\d+)")
_GOLDEN_PASSED = re.compile(
    r"^PASSED: (\d+) scenario\(s\)(?: x (\d+) runs)?", re.M
)
_GOLDEN_FAILED = re.compile(r"^FAILED: (.+)$", re.M)
_NOT_AUTHORITATIVE = "Goldens from this run are not authoritative"
_MERKLE = re.compile(r"Merkle root:\s*([0-9a-f]{64})")
_UNITTEST_RAN = re.compile(r"^Ran (\d+) tests? in ", re.M)


class Result:
    def __init__(self, stage, ok, detail, seconds=0.0):
        self.stage, self.ok, self.detail, self.seconds = (
            stage,
            ok,
            detail,
            seconds,
        )


# -- parsing (pure; host-tested in test_run_all.py) -------------------------


def parse_fx_test(output):
    """(ok, detail) from `fx test` output, by its final RAN line."""
    found = _FX_TEST_SUMMARY.findall(output)
    if not found:
        return False, "fx test printed no summary (build or device failure?)"
    ran, passed, failed = (int(v) for v in found[-1])
    failed_names = re.findall(r"^FAILED: (\S+)", _strip_ansi(output), re.M)
    detail = f"{passed}/{ran} packages passed"
    if failed_names:
        detail += "; failed: " + ", ".join(
            sorted(set(n.split("#")[-1] for n in failed_names))
        )
    return failed == 0 and ran > 0 and passed == ran, detail


def parse_golden(output):
    """(ok, detail) from golden_test.py output."""
    if _NOT_AUTHORITATIVE in output:
        return False, "the harness config was not live (run with --reset)"
    failed = _GOLDEN_FAILED.findall(output)
    if failed:
        return False, "failed: " + failed[-1].strip()
    passed = _GOLDEN_PASSED.findall(output)
    if not passed:
        return False, "golden_test.py printed no summary"
    count, runs = passed[-1]
    return True, f"{count} scenario(s)" + (f" x {runs} runs" if runs else "")


def parse_unittest(output):
    """(ok, detail) from a `python3 -m unittest` run, by its last two lines."""
    ran = _UNITTEST_RAN.findall(output)
    if not ran:
        return False, "no unittest summary (an import error?)"
    count = int(ran[-1])
    if re.search(r"^OK\b", output, re.M) and not re.search(
        r"^FAILED \(", output, re.M
    ):
        return count > 0, f"{count} test(s)"
    failed = re.findall(r"^FAILED \((.*)\)", output, re.M)
    return False, f"{count} test(s), " + (failed[-1] if failed else "failed")


def parse_merkle(output):
    """The merkle root `ffx component show` reports, or None."""
    m = _MERKLE.search(output)
    return m.group(1) if m else None


def manifest_merkle(manifest):
    """The meta.far merkle a package_manifest.json records."""
    for blob in manifest.get("blobs", []):
        if blob.get("path") == "meta/":
            return blob.get("merkle")
    return None


def _strip_ansi(text):
    return re.sub(r"\x1b\[[0-9;]*m", "", text)


# -- running ---------------------------------------------------------------


def _run(cmd, env=None, timeout=None, echo=False, cwd=None):
    """Run `cmd`, returning (returncode, combined output). With `echo`, the
    output streams through so a long stage is visibly alive."""
    proc = subprocess.Popen(
        cmd,
        cwd=cwd or FUCHSIA_DIR,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
    )
    lines = []
    start = time.monotonic()
    for line in proc.stdout:
        lines.append(line)
        if echo:
            sys.stdout.write("    " + line)
            sys.stdout.flush()
        if timeout and time.monotonic() - start > timeout:
            proc.kill()
            lines.append(f"\n(run_all: killed after {timeout:.0f}s)\n")
            break
    proc.wait()
    return proc.returncode, "".join(lines)


def build_dir():
    path = os.path.join(FUCHSIA_DIR, ".fx-build-dir")
    with open(path, "r", encoding="utf-8") as handle:
        return os.path.join(FUCHSIA_DIR, handle.read().strip())


def target():
    """$FUCHSIA_NODENAME, else the single connected target (as device.py)."""
    name = os.environ.get("FUCHSIA_NODENAME")
    if name:
        return name
    code, out = _run(
        ["fx", "ffx", "--machine", "json", "target", "list"], timeout=60
    )
    try:
        targets = json.loads(out[out.index("[") :])
    except ValueError:
        targets = []
    names = [t.get("nodename") for t in targets if t.get("nodename")]
    if len(names) != 1:
        raise SystemExit(
            f"run_all: need exactly one target (or $FUCHSIA_NODENAME); found {names}"
        )
    return names[0]


def stage_build(node):
    problems = []
    for moniker, rel in CHECKED:
        try:
            with open(
                os.path.join(build_dir(), rel), "r", encoding="utf-8"
            ) as handle:
                want = manifest_merkle(json.load(handle))
        except OSError as exc:
            problems.append(f"{rel}: {exc}")
            continue
        _, out = _run(
            ["fx", "ffx", "-t", node, "component", "show", moniker], timeout=60
        )
        got = parse_merkle(out)
        name = moniker.rsplit("/", 1)[-1]
        if got is None:
            problems.append(
                f"{name}: no merkle root from the device (is it running?)"
            )
        elif got != want:
            problems.append(
                f"{name}: device runs {got[:12]}, the build is {want[:12]} -- "
                "build with `fx build` and restart the emulator"
            )
    if problems:
        return False, "; ".join(problems)
    return True, f"{len(CHECKED)} component(s) match the build"


def stage_host():
    ok, details = True, []
    for path in HOST_TESTS:
        _, out = _run(
            [sys.executable, "-m", "unittest", os.path.basename(path[:-3])],
            cwd=os.path.dirname(path),
            timeout=300,
        )
        file_ok, detail = parse_unittest(out)
        ok = ok and file_ok
        details.append(f"{os.path.basename(path)} {detail}")
        if not file_ok:
            print(out)
    code, out = _run([sys.executable, FORMAT_CHECK, "--check"], timeout=600)
    last = (
        out.strip().splitlines()[-1]
        if out.strip()
        else "format.py printed nothing"
    )
    details.append(f"format {last}")
    if code != 0:
        ok = False
        print(out)
        print("   (run `python3 src/camellia/tools/format.py` to format)")
    return ok, "; ".join(details)


def stage_unit(node):
    env = dict(os.environ, FUCHSIA_NODENAME=node)
    _, out = _run(["fx", "test", "//src/camellia"], env=env, timeout=3600)
    return parse_fx_test(out)


def stage_golden(node, repeat, matrix=False, gpu=False, repository=False):
    env = dict(os.environ, FUCHSIA_NODENAME=node)
    cmd = [sys.executable, "-u", GOLDEN, "--reset"] + (
        ["--matrix"] if matrix else []
    )
    cmd += ["--gpu"] if gpu else []
    cmd += ["--repository"] if repository else []
    if repeat > 1:
        cmd += ["--repeat", str(repeat)]
    _, out = _run(cmd, env=env, timeout=3 * 3600, echo=True)
    return parse_golden(out)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--only",
        default=",".join(DEFAULT_STAGES),
        help=f"comma-separated stages to run, of {','.join(STAGES)} "
        f"(default: {','.join(DEFAULT_STAGES)})",
    )
    parser.add_argument(
        "--golden-repeat",
        type=int,
        default=1,
        help="run the golden scenarios N times in a row (T3's acceptance is 3)",
    )
    args = parser.parse_args(argv)
    wanted = [s.strip() for s in args.only.split(",") if s.strip()]
    unknown = [s for s in wanted if s not in STAGES]
    if unknown:
        parser.error(f"unknown stage(s): {', '.join(unknown)}")

    node = target()
    print(f"run_all: target {node}")
    results = []
    for stage in STAGES:
        if stage not in wanted:
            continue
        print(f"\n== {stage}")
        start = time.monotonic()
        if stage == "host":
            ok, detail = stage_host()
        elif stage == "build":
            ok, detail = stage_build(node)
        elif stage == "unit":
            ok, detail = stage_unit(node)
        elif stage == "golden":
            ok, detail = stage_golden(node, args.golden_repeat)
        elif stage == "gpu":
            ok, detail = stage_golden(node, args.golden_repeat, gpu=True)
        elif stage == "repository":
            ok, detail = stage_golden(node, args.golden_repeat, repository=True)
        else:
            ok, detail = stage_golden(node, args.golden_repeat, matrix=True)
        results.append(Result(stage, ok, detail, time.monotonic() - start))
        print(f"   {'PASS' if ok else 'FAIL'}  {detail}")
        if stage == "build" and not ok:
            print(
                "   (stopping: every later stage would test a different build)"
            )
            break

    print("\n== summary")
    for r in results:
        print(
            f"   {r.stage:<7} {'PASS' if r.ok else 'FAIL'}  {r.seconds:6.0f}s  {r.detail}"
        )
    skipped = [s for s in wanted if s not in {r.stage for r in results}]
    for s in skipped:
        print(f"   {s:<7} NOT RUN")
    green = results and all(r.ok for r in results) and not skipped
    print("\nGREEN" if green else "\nRED")
    return 0 if green else 1


if __name__ == "__main__":
    sys.exit(main())
