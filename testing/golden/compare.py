# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""The three-tier tolerance model (design doc B8 section 3.2).

An exact-match golden would be ideal and is not achievable: SwiftShader is
deterministic for a given build, but antialiasing shifts under toolchain rolls,
and a harness that cries wolf after every `jiri update` gets disabled. Equally,
a loose "percentage of pixels differ" threshold hides the failures that matter --
a whole titlebar rendering in the wrong colour can be a small fraction of a
frame.

So three tiers, each answering a different question:

* **tolerance** (default 3/255) -- is this pixel meaningfully different at all?
  Below this is AA wobble.
* **budget** (default 0.1% of pixels) -- how many pixels may exceed it? Enough
  to absorb a resampled glyph edge, not enough to absorb a moved control.
* **hard** (default 32/255) -- a delta this large is never antialiasing. One
  such pixel fails the crop regardless of budget, which is what catches a
  recoloured ring, a swapped channel, or chrome that moved.

Distance is the **max channel delta over RGBA**, not a euclidean or perceptual
metric. Perceptual weighting is wrong for this job: a golden's question is "did
the renderer change", not "would a human notice", and a channel swap that leaves
luminance intact must fail loudly. Alpha is included because a screenshot is
opaque everywhere -- an alpha that is not 255 means something leaked.
"""

DEFAULT_TOLERANCE = 3
DEFAULT_BUDGET = 0.001
DEFAULT_HARD = 32


class SizeMismatch(Exception):
    """Golden and actual differ in dimensions -- never a tolerance question."""


class Result:
    """The verdict for one crop, plus everything needed to explain it."""

    def __init__(
        self, width, height, over, worst, worst_at, hard_count, budget
    ):
        self.width = width
        self.height = height
        self.total = width * height
        self.over = over
        self.worst = worst
        self.worst_at = worst_at
        self.hard_count = hard_count
        self.budget = budget

    @property
    def allowed(self):
        """Pixels permitted to exceed the tolerance, rounded down."""
        return int(self.total * self.budget)

    @property
    def passed(self):
        return self.hard_count == 0 and self.over <= self.allowed

    def reason(self):
        """Why it failed, in the order a reader should care about."""
        if self.hard_count:
            x, y = self.worst_at
            return (
                f"{self.hard_count} pixel(s) past the hard limit; worst delta "
                f"{self.worst} at ({x}, {y})"
            )
        if self.over > self.allowed:
            pct = 100.0 * self.over / self.total
            return (
                f"{self.over} of {self.total} pixels ({pct:.3f}%) exceed the "
                f"tolerance, budget allows {self.allowed}"
            )
        return "ok"

    def summary(self):
        return (
            f"{self.width}x{self.height} worst={self.worst} "
            f"over={self.over}/{self.allowed} hard={self.hard_count}"
        )


def compare(
    golden,
    actual,
    tolerance=DEFAULT_TOLERANCE,
    budget=DEFAULT_BUDGET,
    hard=DEFAULT_HARD,
):
    """Compare two `(w, h, bytes)` images under the tolerance model."""
    gw, gh, gp = golden
    aw, ah, ap = actual
    if (gw, gh) != (aw, ah):
        raise SizeMismatch(f"golden is {gw}x{gh}, actual is {aw}x{ah}")
    over = hard_count = worst = 0
    worst_at = (0, 0)
    for index in range(0, len(gp), 4):
        # Cheap identical-pixel skip: the overwhelming majority of a chrome
        # crop is flat fill, and this keeps the slow path off it entirely.
        if gp[index : index + 4] == ap[index : index + 4]:
            continue
        delta = max(
            abs(gp[index] - ap[index]),
            abs(gp[index + 1] - ap[index + 1]),
            abs(gp[index + 2] - ap[index + 2]),
            abs(gp[index + 3] - ap[index + 3]),
        )
        if delta > worst:
            pixel = index // 4
            worst, worst_at = delta, (pixel % gw, pixel // gw)
        if delta > tolerance:
            over += 1
            if delta > hard:
                hard_count += 1
    return Result(gw, gh, over, worst, worst_at, hard_count, budget)


def heatmap(golden, actual, tolerance=DEFAULT_TOLERANCE, hard=DEFAULT_HARD):
    """Render the difference as an opaque image, for a human to look at.

    Deliberately not a subtraction: a raw delta image of a subtle regression is
    near-black and tells you nothing. Instead the unchanged image is shown
    dimmed in grey, so you can see *where* in the chrome you are, with
    differences painted over it -- amber for over-tolerance, magenta for a hard
    failure. The first thing anyone asks of a failed golden is "where", and this
    answers it without a second window.
    """
    gw, gh, gp = golden
    _, _, ap = actual
    out = bytearray(len(gp))
    for index in range(0, len(gp), 4):
        delta = max(
            abs(gp[index] - ap[index]),
            abs(gp[index + 1] - ap[index + 1]),
            abs(gp[index + 2] - ap[index + 2]),
            abs(gp[index + 3] - ap[index + 3]),
        )
        if delta > hard:
            out[index : index + 4] = b"\xff\x00\xff\xff"
        elif delta > tolerance:
            out[index : index + 4] = b"\xff\xb0\x00\xff"
        else:
            # Luma of the golden, dimmed, as context.
            grey = (
                gp[index] * 54 + gp[index + 1] * 183 + gp[index + 2] * 19
            ) >> 10
            out[index : index + 4] = bytes((grey, grey, grey, 255))
    return gw, gh, bytes(out)
