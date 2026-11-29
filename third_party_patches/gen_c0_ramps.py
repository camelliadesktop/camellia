#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""Generates the C0 colour-policy reference ramps.

These are *reference* images, not goldens: they are computed here on the host
from the policy in documentation/c0_color_blend_policy.md, so they show what
each blend domain is supposed to produce. The device goldens come later, from
C4's on-FEMU run through the B8 harness; comparing the two is the check.

Each ramp is an 11-step strip drawn over both a white and a black backdrop,
because a gamma error is invisible against one and obvious against the other.

Run:  python3 third_party_patches/gen_c0_ramps.py
Out:  documentation/assets/c0/{opacity_ramp_naive,opacity_ramp_perceptual}.png
"""

import pathlib
import struct
import zlib

GAMMA = 2.2
STEPS = 11
SWATCH_W, SWATCH_H = 64, 64
FG = (0xCB, 0xA6, 0xF7)  # Camellia mauve, true RGB


def to_linear(v):
    """sRGB-encoded byte -> linear light, using the policy's 2.2 approximation."""
    return (v / 255.0) ** GAMMA


def to_srgb(v):
    """Linear light -> sRGB-encoded byte."""
    return round(max(0.0, min(1.0, v)) ** (1.0 / GAMMA) * 255.0)


def composite(fg, bg, alpha):
    """Source-over **in linear light**, which is what Flatland does.

    This is the whole reason the document exists, and it is easy to get wrong:
    lerping the sRGB-encoded bytes directly (the obvious implementation, and
    what tiny-skia does inside a buffer) is a *different* operation and
    produces a visibly different ramp. `alpha` here is already a linear-space
    coverage -- i.e. the value that would be handed to `SetOpacity`.
    """
    return tuple(
        to_srgb(to_linear(f) * alpha + to_linear(b) * (1.0 - alpha))
        for f, b in zip(fg, bg)
    )


def write_png(path, rows):
    """Minimal RGB8 PNG writer -- no third-party imaging dependency."""
    height = len(rows)
    width = len(rows[0])
    raw = b"".join(b"\x00" + bytes(v for px in row for v in px) for row in rows)

    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def ramp(alpha_for_step):
    """Two bands -- over white, then over black -- of STEPS swatches."""
    rows = []
    for backdrop in ((255, 255, 255), (0, 0, 0)):
        band = []
        for step in range(STEPS):
            colour = composite(FG, backdrop, alpha_for_step(step / (STEPS - 1)))
            band.extend([colour] * SWATCH_W)
        rows.extend([band] * SWATCH_H)
    return rows


def main():
    out = pathlib.Path(__file__).resolve().parent.parent / "documentation/assets/c0"
    out.mkdir(parents=True, exist_ok=True)

    # THE BUG: a time-linear alpha handed straight to SetOpacity, which uses it
    # as a linear-space coverage. Perceptually back-loaded -- the steps crowd
    # together at the opaque end and the transparent end falls off a cliff.
    write_png(out / "opacity_ramp_naive.png", ramp(lambda p: p))

    # THE POLICY (decision 4): perceptual progress p through
    # perceptual_to_linear_alpha before it reaches SetOpacity. Evenly spaced to
    # the eye, which is what an animation curve and a TOML opacity both mean.
    write_png(out / "opacity_ramp_perceptual.png", ramp(lambda p: p**GAMMA))

    for f in sorted(out.glob("*.png")):
        print(f"wrote {f.relative_to(out.parent.parent)} ({f.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
