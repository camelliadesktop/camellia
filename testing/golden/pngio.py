# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Minimal PNG reader/writer for the one format B8 deals in: 8-bit RGBA.

Standard library only, on purpose (design doc B8 section 8.1). This host's
python has no PIL, and a golden harness that needs a `pip install` before it can
tell you whether the compositor regressed is a harness nobody runs.

Two rules encoded here, both learned from real captures:

* **Stop at IEND, never trust the file length.** `ffx target screenshot
  --format png` writes a valid ~32 KB PNG stream and then pads the file out to
  the raw buffer size (8294400 bytes for 1920x1080). Reading to EOF, or sizing
  anything from `len(data)`, gets 8 MB of zeros.
* **Images are (width, height, bytes) triples**, RGBA8, tightly packed. No class
  wrapper: every consumer here wants the raw buffer, and `bytes` slicing is the
  fastest thing in the interpreter.
"""

import struct
import zlib

MAGIC = b"\x89PNG\r\n\x1a\n"


class PngError(Exception):
    """Raised for anything this decoder deliberately does not handle."""


def decode(data):
    """Decode an 8-bit RGBA non-interlaced PNG into `(w, h, bytes)`.

    Rejects every other colour type and bit depth rather than converting: the
    only producer is our own encoder or a check of a golden we wrote, so an
    unexpected format means something upstream changed and should be loud.
    """
    if data[:8] != MAGIC:
        raise PngError("not a PNG")
    header, idat, offset = None, [], 8
    while offset + 8 <= len(data):
        (length,) = struct.unpack(">I", data[offset : offset + 4])
        kind = data[offset + 4 : offset + 8]
        body = data[offset + 8 : offset + 8 + length]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat.append(body)
        elif kind == b"IEND":
            break  # Never read past this -- see the module docstring.
        offset += 12 + length
    if header is None:
        raise PngError("no IHDR")
    width, height, depth, colour, compression, filt, interlace = header
    if (depth, colour, compression, filt, interlace) != (8, 6, 0, 0, 0):
        raise PngError(f"unsupported PNG variant: {header}")
    return (
        width,
        height,
        _unfilter(zlib.decompress(b"".join(idat)), width, height),
    )


def _unfilter(raw, width, height):
    """Reverse the PNG per-scanline filters. RGBA8, so bpp is fixed at 4."""
    bpp, stride = 4, width * 4
    out = bytearray(height * stride)
    previous = bytes(stride)
    pos = 0
    for y in range(height):
        kind = raw[pos]
        pos += 1
        line = bytearray(raw[pos : pos + stride])
        pos += stride
        if kind == 0:
            pass
        elif kind == 1:  # Sub
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 0xFF
        elif kind == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + previous[i]) & 0xFF
        elif kind == 3:  # Average
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((left + previous[i]) >> 1)) & 0xFF
        elif kind == 4:  # Paeth
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                upleft = previous[i - bpp] if i >= bpp else 0
                up = previous[i]
                pa, pb, pc = (
                    abs(up - upleft),
                    abs(left - upleft),
                    abs(left + up - 2 * upleft),
                )
                if pa <= pb and pa <= pc:
                    pred = left
                elif pb <= pc:
                    pred = up
                else:
                    pred = upleft
                line[i] = (line[i] + pred) & 0xFF
        else:
            raise PngError(f"unknown filter {kind} on row {y}")
        out[y * stride : (y + 1) * stride] = line
        previous = bytes(line)
    return bytes(out)


def encode(width, height, pixels):
    """Encode RGBA8 `pixels` as a PNG.

    Filter 0 on every row. Goldens are small crops of mostly-flat chrome, so
    zlib alone gets them to a few KB; picking filters per row would cost more
    python time than it saves bytes, and a deterministic encoder is worth more
    here than a small one -- `--update` should rewrite a byte-identical file
    when nothing changed.
    """
    stride = width * 4
    if len(pixels) != height * stride:
        raise PngError(f"expected {height * stride} bytes, got {len(pixels)}")
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw += pixels[y * stride : (y + 1) * stride]

    def chunk(kind, body):
        return (
            struct.pack(">I", len(body))
            + kind
            + body
            + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
        )

    return (
        MAGIC
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def from_bgra(width, height, data):
    """Convert a raw `ffx target screenshot --format bgra` buffer to RGBA8.

    The capture is tightly packed with no stride padding (verified at
    1920x1080: exactly w*h*4 bytes), so this is a pure channel swap.
    """
    if len(data) != width * height * 4:
        raise PngError(
            f"expected {width * height * 4} bgra bytes, got {len(data)}"
        )
    out = bytearray(data)
    out[0::4] = data[2::4]
    out[2::4] = data[0::4]
    return bytes(out)


def crop(width, height, pixels, x, y, w, h):
    """Extract a sub-rectangle as its own `(w, h, bytes)` image."""
    if w <= 0 or h <= 0:
        raise PngError(f"crop {w}x{h} is empty")
    if x < 0 or y < 0 or x + w > width or y + h > height:
        raise PngError(
            f"crop {w}x{h}+{x}+{y} does not fit inside {width}x{height}"
        )
    stride = width * 4
    out = bytearray(h * w * 4)
    for row in range(h):
        start = (y + row) * stride + x * 4
        out[row * w * 4 : (row + 1) * w * 4] = pixels[start : start + w * 4]
    return w, h, bytes(out)


def read(path):
    """Read a PNG file into `(w, h, bytes)`."""
    with open(path, "rb") as handle:
        return decode(handle.read())


def write(path, width, height, pixels):
    """Write `(w, h, bytes)` to a PNG file."""
    with open(path, "wb") as handle:
        handle.write(encode(width, height, pixels))
