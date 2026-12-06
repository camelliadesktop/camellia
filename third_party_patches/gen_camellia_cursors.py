#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""G4b: cut GNOME's Adwaita cursor sheet into one SVG per cursor.

GNOME draws every cursor on one Inkscape sheet,
`adwaita-icon-theme-legacy/src/cursors/adwaita.svg`, with a `slices` layer
naming a 24 x 24 rect per cursor (and per spinner frame). This script:

1. fetches the repository at a pinned commit (blobless, only the files used);
2. writes, for each slice Camellia uses, a standalone SVG whose `viewBox` is
   the slice and which holds only the sheet elements whose painted extent
   (stroke and blur included) reaches it, plus the `defs` they reference;
3. reads each cursor's hotspot from GNOME's own built cursors
   (`AdwaitaLegacy/cursors/`, Xcursor files, at the 24 px size);
4. copies the licence files;
5. verifies every output: rendered with `rsvg-convert`, it must match the same
   area of the whole sheet (hidden layers removed) pixel for pixel, within a
   small tolerance for anti-aliasing at the clip edge.

Output: //src/camellia/camellia_wm/cursors/ (checked in). Needs git,
rsvg-convert and ImageMagick's `magick` (verification only). The artwork is
GNOME's, CC BY-SA 3.0 (or LGPL-3.0); see camellia_wm/cursors/README.md and
NOTICE. Documentation: documentation/g4b_app_cursor_shapes.md section 3.
"""

import argparse
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

REPO = "https://gitlab.gnome.org/GNOME/adwaita-icon-theme-legacy.git"
COMMIT = "700a078648fca62ba2452c50429ff89723457235"
SHEET = "src/cursors/adwaita.svg"
BUILT = "AdwaitaLegacy/cursors"

# The 34 slices of the sheet Camellia draws: CSS's and Wayland
# cursor-shape-v1's names. `move` and `dnd-ask` are aliases in GNOME's own
# build (the arrow and `context-menu`), resolved in the window manager.
SHAPES = [
    "default",
    "context-menu",
    "help",
    "pointer",
    "progress",
    "wait",
    "cell",
    "crosshair",
    "text",
    "vertical-text",
    "alias",
    "copy",
    "no-drop",
    "not-allowed",
    "grab",
    "grabbing",
    "e-resize",
    "n-resize",
    "ne-resize",
    "nw-resize",
    "s-resize",
    "se-resize",
    "sw-resize",
    "w-resize",
    "ew-resize",
    "ns-resize",
    "nesw-resize",
    "nwse-resize",
    "col-resize",
    "row-resize",
    "all-scroll",
    "zoom-in",
    "zoom-out",
    "all-resize",
]
# Animated: frames `<name>_0001` .. `_0060` on the sheet. Frame 1 is the
# shape's own file (`wait.svg`); the rest are `wait_0002.svg` ...
SPINNERS = {"wait": 60, "progress": 60}
FRAME_MS = 16  # GNOME's xcursor frame delay, measured from the built files.

SVG_NS = "http://www.w3.org/2000/svg"
XLINK_NS = "http://www.w3.org/1999/xlink"
INK_NS = "http://www.inkscape.org/namespaces/inkscape"
LABEL = f"{{{INK_NS}}}label"
HREFS = (f"{{{XLINK_NS}}}href", "href")

HEADER = """
  Cursor artwork: GNOME Project, https://www.gnome.org
  From the Adwaita cursor theme, adwaita-icon-theme-legacy
  ({repo}, commit {commit}), src/cursors/adwaita.svg, slice "{slice}".
  Licence: Creative Commons Attribution-ShareAlike 3.0 (CC BY-SA 3.0),
  https://creativecommons.org/licenses/by-sa/3.0/ (or GNU LGPL v3); see
  LICENSE-adwaita-icon-theme in this directory.
  Cut from the sheet by Camellia's third_party_patches/gen_camellia_cursors.py:
  only the elements that reach this slice are kept; nothing is redrawn.
"""


def tag(e):
    return e.tag.rsplit("}", 1)[-1]


# --- geometry: conservative bounding boxes in sheet coordinates ------------

IDENT = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)  # (a b c d e f), SVG matrix order


def mul(m, n):
    a, b, c, d, e, f = m
    A, B, C, D, E, F = n
    return (
        a * A + c * B,
        b * A + d * B,
        a * C + c * D,
        b * C + d * D,
        a * E + c * F + e,
        b * E + d * F + f,
    )


def parse_transform(s):
    m = IDENT
    if not s:
        return m
    for name, args in re.findall(r"(\w+)\s*\(([^)]*)\)", s):
        v = [float(x) for x in re.findall(r"[-+]?(?:\d*\.\d+|\d+\.?)(?:[eE][-+]?\d+)?", args)]
        if name == "matrix":
            t = tuple(v)
        elif name == "translate":
            t = (1, 0, 0, 1, v[0], v[1] if len(v) > 1 else 0.0)
        elif name == "scale":
            sy = v[1] if len(v) > 1 else v[0]
            t = (v[0], 0, 0, sy, 0, 0)
        elif name == "rotate":
            r = math.radians(v[0])
            cs, sn = math.cos(r), math.sin(r)
            t = (cs, sn, -sn, cs, 0, 0)
            if len(v) == 3:
                cx, cy = v[1], v[2]
                t = mul(mul((1, 0, 0, 1, cx, cy), t), (1, 0, 0, 1, -cx, -cy))
        else:
            raise ValueError(f"unsupported transform {name}")
        m = mul(m, t)
    return m


def apply(m, x, y):
    a, b, c, d, e, f = m
    return (a * x + c * y + e, b * x + d * y + f)


def box_of_points(pts):
    xs = [p[0] for p in pts]
    ys = [p[1] for p in pts]
    return (min(xs), min(ys), max(xs), max(ys))


def transform_box(m, box, pad):
    x0, y0, x1, y1 = box
    x0, y0, x1, y1 = x0 - pad, y0 - pad, x1 + pad, y1 + pad
    return box_of_points([apply(m, x, y) for x, y in ((x0, y0), (x1, y0), (x0, y1), (x1, y1))])


NUM = re.compile(r"[-+]?(?:\d*\.\d+|\d+\.?)(?:[eE][-+]?\d+)?")
TOKEN = re.compile(r"[MmLlHhVvCcSsQqTtAaZz]|[-+]?(?:\d*\.\d+|\d+\.?)(?:[eE][-+]?\d+)?")
ARITY = {"m": 2, "l": 2, "h": 1, "v": 1, "c": 6, "s": 4, "q": 4, "t": 2, "a": 7, "z": 0}


def path_points(d):
    """Every point a path can reach: end and control points (a curve lies in
    the hull of its control points) and, for arcs, the endpoints grown by the
    larger radius. Conservative, which is all pruning needs."""
    toks = TOKEN.findall(d)
    pts = []
    x = y = sx = sy = 0.0
    i = 0
    cmd = None
    while i < len(toks):
        t = toks[i]
        if t.isalpha():
            cmd = t
            i += 1
            if cmd in "zZ":
                x, y = sx, sy
                pts.append((x, y))
                continue
        if cmd is None:
            raise ValueError("path data does not start with a command")
        lc = cmd.lower()
        n = ARITY[lc]
        args = [float(v) for v in toks[i : i + n]]
        i += n
        rel = cmd.islower()
        if lc in "ml":
            nx, ny = args
            if rel:
                nx, ny = x + nx, y + ny
            x, y = nx, ny
            pts.append((x, y))
            if lc == "m":
                sx, sy = x, y
                cmd = "l" if rel else "L"
        elif lc == "h":
            x = x + args[0] if rel else args[0]
            pts.append((x, y))
        elif lc == "v":
            y = y + args[0] if rel else args[0]
            pts.append((x, y))
        elif lc in "csqt":
            coords = [(args[k], args[k + 1]) for k in range(0, n, 2)]
            if rel:
                coords = [(x + cx, y + cy) for cx, cy in coords]
            pts.extend(coords)
            x, y = coords[-1]
        elif lc == "a":
            rx, ry = abs(args[0]), abs(args[1])
            nx, ny = args[5], args[6]
            if rel:
                nx, ny = x + nx, y + ny
            r = max(rx, ry)
            for px, py in ((x, y), (nx, ny)):
                pts.extend([(px - r, py - r), (px + r, py + r)])
            x, y = nx, ny
    return pts


def style_of(e):
    out = {}
    for part in (e.get("style") or "").split(";"):
        if ":" in part:
            k, v = part.split(":", 1)
            out[k.strip()] = v.strip()
    for k in ("fill", "stroke", "stroke-width", "display", "filter", "visibility"):
        if e.get(k) is not None and k not in out:
            out[k] = e.get(k)
    return out


class Sheet:
    def __init__(self, path):
        ET.register_namespace("", SVG_NS)
        ET.register_namespace("xlink", XLINK_NS)
        self.tree = ET.parse(path)
        self.root = self.tree.getroot()
        self.by_id = {e.get("id"): e for e in self.root.iter() if e.get("id")}
        self.defs = next(e for e in self.root if tag(e) == "defs")
        # Elements some `use` draws: a pruned copy of one would draw only part
        # of what the `use` expects, so they are kept whole.
        self.used = {self.href(e) for e in self.root.iter() if tag(e) == "use"} - {None}

    def blur_pad(self, st):
        """3 sigma of a referenced Gaussian blur, in the element's units."""
        m = re.match(r"url\(#([^)]+)\)", st.get("filter", ""))
        if not m:
            return 0.0
        f = self.by_id.get(m.group(1))
        if f is None:
            return 0.0
        pad = 0.0
        for fe in f.iter():
            if tag(fe) == "feGaussianBlur":
                sd = [float(v) for v in NUM.findall(fe.get("stdDeviation", "0"))]
                pad = max(pad, 3.0 * max(sd or [0.0]))
        return pad

    def local_box(self, e):
        """Box of a leaf in its own coordinates (before its transform)."""
        t = tag(e)
        if t == "path":
            pts = path_points(e.get("d", ""))
            return box_of_points(pts) if pts else None
        if t == "rect":
            x, y = float(e.get("x", 0)), float(e.get("y", 0))
            return (x, y, x + float(e.get("width", 0)), y + float(e.get("height", 0)))
        if t in ("circle", "ellipse"):
            cx, cy = float(e.get("cx", 0)), float(e.get("cy", 0))
            rx = float(e.get("r", e.get("rx", 0)))
            ry = float(e.get("r", e.get("ry", 0)))
            return (cx - rx, cy - ry, cx + rx, cy + ry)
        return None

    def extent(self, e, m):
        """Painted extent of `e` (and its subtree) under parent matrix `m`,
        in sheet coordinates; None if it paints nothing."""
        st = style_of(e)
        if st.get("display") == "none":
            return None
        m = mul(m, parse_transform(e.get("transform")))
        pad = self.blur_pad(st)
        t = tag(e)
        if t == "use":
            ref = self.by_id.get(self.href(e))
            if ref is None:
                return None
            um = mul(m, (1, 0, 0, 1, float(e.get("x", 0)), float(e.get("y", 0))))
            b = self.extent(ref, um)
            return grow(b, pad * scale_of(m)) if b else None
        if t in ("g", "svg", "a", "switch"):
            boxes = [self.extent(c, m) for c in e]
            boxes = [b for b in boxes if b]
            if not boxes:
                return None
            return grow(union(boxes), pad * scale_of(m))
        box = self.local_box(e)
        if box is None:
            return None
        sw = 0.0
        if st.get("stroke", "none") != "none":
            sw = float(NUM.findall(st.get("stroke-width", "1"))[0])
        return transform_box(m, box, sw / 2.0 + pad)

    @staticmethod
    def href(e):
        for k in HREFS:
            v = e.get(k)
            if v and v.startswith("#"):
                return v[1:]
        return None


def grow(b, p):
    return (b[0] - p, b[1] - p, b[2] + p, b[3] + p)


def union(boxes):
    return (
        min(b[0] for b in boxes),
        min(b[1] for b in boxes),
        max(b[2] for b in boxes),
        max(b[3] for b in boxes),
    )


def scale_of(m):
    a, b, c, d, _, _ = m
    return max(math.hypot(a, b), math.hypot(c, d))


def meets(b, r):
    return b and b[0] < r[2] and b[2] > r[0] and b[1] < r[3] and b[3] > r[1]


# --- cutting ---------------------------------------------------------------


def drawn_layers(sheet):
    """The layers GNOME's build renders: not hidden, not `-`-prefixed, not the
    slices themselves."""
    out = []
    for e in sheet.root:
        if tag(e) != "g":
            continue
        label = e.get(LABEL) or ""
        if label == "slices" or label.startswith("-"):
            continue
        if style_of(e).get("display") == "none":
            continue
        out.append(e)
    return out


def prune(sheet, e, m, rect):
    """A copy of `e` keeping only the descendants that reach `rect`, or None."""
    if not meets(sheet.extent(e, m), rect):
        return None
    if tag(e) != "g" or e.get("id") in sheet.used:
        return copy_shallow(e, deep=True)
    em = mul(m, parse_transform(e.get("transform")))
    kept = [k for k in (prune(sheet, c, em, rect) for c in e) if k is not None]
    if not kept:
        return None
    out = copy_shallow(e, deep=False)
    out.extend(kept)
    return out


def copy_shallow(e, deep):
    out = ET.Element(e.tag, clean_attrs(e.attrib))
    out.text, out.tail = e.text, None
    if deep:
        for c in e:
            out.append(copy_shallow(c, True))
    return out


def clean_attrs(attrs):
    """Drop Inkscape / Sodipodi editor attributes; keep SVG and xlink."""
    out = {}
    for k, v in attrs.items():
        if k.startswith("{") and not k.startswith((f"{{{XLINK_NS}}}",)):
            continue
        out[k] = v
    return out


def references(e, sheet):
    """Ids referenced from `e`'s subtree: url(#...) and hrefs."""
    found = set()
    for n in e.iter():
        for v in n.attrib.values():
            found.update(re.findall(r"url\(#([^)]+)\)", v))
        h = Sheet.href(n)
        if h:
            found.add(h)
    return found


def cut(sheet, layers, name, rect):
    body = []
    for layer in layers:
        k = prune(sheet, layer, IDENT, rect)
        if k is not None:
            body.append(k)
    if not body:
        raise SystemExit(f"slice {name}: nothing reaches it")
    present = {n.get("id") for b in body for n in b.iter() if n.get("id")}
    defs = []
    todo = set().union(*(references(b, sheet) for b in body))
    seen = set()
    while todo:
        i = todo.pop()
        if i in seen or i in present:
            continue
        seen.add(i)
        src = sheet.by_id.get(i)
        if src is None:
            raise SystemExit(f"slice {name}: dangling reference #{i}")
        c = copy_shallow(src, deep=True)
        defs.append(c)
        todo |= references(c, sheet)
        present.update(n.get("id") for n in c.iter() if n.get("id"))
    x0, y0, x1, y1 = rect
    root = ET.Element(
        f"{{{SVG_NS}}}svg",
        {
            "width": "24",
            "height": "24",
            "viewBox": f"{fmt(x0)} {fmt(y0)} {fmt(x1 - x0)} {fmt(y1 - y0)}",
        },
    )
    root.append(ET.Comment(HEADER.format(repo=REPO, commit=COMMIT, slice=name)))
    if defs:
        d = ET.SubElement(root, f"{{{SVG_NS}}}defs")
        d.extend(sorted(defs, key=lambda n: n.get("id")))
    root.extend(body)
    ET.indent(root, space=" ")
    return ET.tostring(root, encoding="unicode", xml_declaration=False) + "\n"


def fmt(v):
    return f"{v:.5f}".rstrip("0").rstrip(".")


# --- hotspots from GNOME's built Xcursor files ------------------------------


def xcursor_hotspot(path, size=24):
    data = open(path, "rb").read()
    if data[:4] != b"Xcur":
        raise SystemExit(f"{path}: not an Xcursor file")
    ntoc = struct.unpack_from("<I", data, 12)[0]
    for i in range(ntoc):
        typ, sub, pos = struct.unpack_from("<III", data, 16 + 12 * i)
        if typ == 0xFFFD0002 and sub == size:
            _, _, _, _, w, h, xh, yh, _ = struct.unpack_from("<9I", data, pos)
            return xh, yh
    raise SystemExit(f"{path}: no {size} px image")


# --- verification ----------------------------------------------------------


def render(svg_path, png_path, zoom):
    subprocess.run(
        ["rsvg-convert", "--zoom", str(zoom), "-o", png_path, svg_path],
        check=True,
    )


def verify(sheet_path, out_dir, slices, layers_sheet, work, zoom=4):
    """Render the cleaned whole sheet once, crop each slice, and compare with
    the cut file. Fails on any visible difference."""
    full = os.path.join(work, "full.png")
    render(layers_sheet, full, zoom)
    worst = 0.0
    for name, rect, fname in slices:
        x0, y0, x1, y1 = rect
        crop = os.path.join(work, f"crop-{fname}.png")
        mine = os.path.join(work, f"mine-{fname}.png")
        geom = f"{round((x1 - x0) * zoom)}x{round((y1 - y0) * zoom)}+{round(x0 * zoom)}+{round(y0 * zoom)}"
        subprocess.run(["magick", full, "-crop", geom, "+repage", crop], check=True)
        render(os.path.join(out_dir, fname), mine, zoom)
        r = subprocess.run(
            ["magick", "compare", "-metric", "RMSE", crop, mine, "null:"],
            capture_output=True,
            text=True,
        )
        m = re.search(r"\(([\d.eE+-]+)\)", r.stderr)
        if not m:
            raise SystemExit(f"{fname}: compare failed: {r.stderr.strip()}")
        err = float(m.group(1))
        worst = max(worst, err)
        if err > 0.01:
            raise SystemExit(f"{fname}: differs from the sheet (normalised RMSE {err:.4f})")
    print(f"verified {len(slices)} files against the sheet; worst RMSE {worst:.5f}")


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", default=os.path.join(here, "..", "camellia_wm", "cursors"))
    ap.add_argument(
        "--source",
        help="an existing checkout of adwaita-icon-theme-legacy at the pinned "
        "commit (default: fetch it)",
    )
    ap.add_argument("--no-verify", action="store_true")
    args = ap.parse_args()

    with tempfile.TemporaryDirectory(prefix="camellia-cursors-") as work:
        src = args.source
        if not src:
            src = os.path.join(work, "src")
            git = ["git", "-C", src]
            subprocess.run(
                ["git", "clone", "-q", "--filter=blob:none", "--no-checkout", REPO, src],
                check=True,
            )
            subprocess.run(
                git + ["checkout", "-q", COMMIT, "--", SHEET, BUILT, "COPYING", "COPYING_CCBYSA3"],
                check=True,
            )
        head = subprocess.run(
            ["git", "-C", src, "rev-parse", "HEAD"], capture_output=True, text=True
        ).stdout.strip()
        if args.source and head != COMMIT:
            print(f"warning: {src} is at {head}, not the pinned {COMMIT}", file=sys.stderr)

        sheet = Sheet(os.path.join(src, SHEET))
        layers = drawn_layers(sheet)
        rects = {}
        for g in sheet.root:
            if tag(g) == "g" and g.get(LABEL) == "slices":
                for r in g:
                    x, y = float(r.get("x")), float(r.get("y"))
                    w, h = float(r.get("width")), float(r.get("height"))
                    rects[r.get("id")] = (x, y, x + w, y + h)

        out = os.path.abspath(args.out)
        if os.path.isdir(out):
            for f in os.listdir(out):
                if f.endswith(".svg") or f in ("hotspots.txt", "cursors.gni"):
                    os.remove(os.path.join(out, f))
        os.makedirs(out, exist_ok=True)

        jobs = []  # (slice id, rect, file name)
        for name in SHAPES:
            sid = f"{name}_0001" if name in SPINNERS else name
            if sid not in rects:
                raise SystemExit(f"the sheet has no slice {sid!r}")
            jobs.append((sid, rects[sid], f"{name}.svg"))
            for k in range(2, SPINNERS.get(name, 1) + 1):
                fid = f"{name}_{k:04d}"
                if fid not in rects:
                    raise SystemExit(f"the sheet has no slice {fid!r}")
                jobs.append((fid, rects[fid], f"{fid}.svg"))

        for sid, rect, fname in jobs:
            with open(os.path.join(out, fname), "w") as f:
                f.write(cut(sheet, layers, sid, rect))

        lines = [
            "# G4b: cursor hotspots, in the 24-unit slice of each SVG, read from",
            "# GNOME's built Xcursor files (AdwaitaLegacy/cursors, 24 px) at",
            f"# adwaita-icon-theme-legacy {COMMIT}.",
            "# Generated by third_party_patches/gen_camellia_cursors.py; do not edit.",
            f"# frames: wait {SPINNERS['wait']}, progress {SPINNERS['progress']}, {FRAME_MS} ms each",
        ]
        for name in SHAPES:
            hx, hy = xcursor_hotspot(os.path.join(src, BUILT, name))
            lines.append(f"{name} {hx} {hy}")
        with open(os.path.join(out, "hotspots.txt"), "w") as f:
            f.write("\n".join(lines) + "\n")

        gni = [
            "# Copyright 2026 The Camellia Contributors. All rights reserved.",
            "# Use of this source code is governed by a BSD-style license that can be",
            "# found in the LICENSE file.",
            "",
            "# G4b: the cursor files the window manager packages under",
            "# /pkg/data/cursors/. Generated by",
            "# third_party_patches/gen_camellia_cursors.py; do not edit.",
            "camellia_cursor_files = [",
        ]
        gni += [f'  "{f}",' for f in sorted([j[2] for j in jobs] + ["hotspots.txt", "LICENSE-CC-BY-SA-3.0", "LICENSE-adwaita-icon-theme"])]
        gni.append("]")
        with open(os.path.join(out, "cursors.gni"), "w") as f:
            f.write("\n".join(gni) + "\n")

        shutil.copyfile(os.path.join(src, "COPYING"), os.path.join(out, "LICENSE-adwaita-icon-theme"))
        shutil.copyfile(os.path.join(src, "COPYING_CCBYSA3"), os.path.join(out, "LICENSE-CC-BY-SA-3.0"))

        print(f"wrote {len(jobs)} SVGs and hotspots.txt to {out}")

        if not args.no_verify:
            clean = os.path.join(work, "clean.svg")
            root = ET.Element(sheet.root.tag, clean_attrs(sheet.root.attrib))
            root.append(copy_shallow(sheet.defs, deep=True))
            for layer in layers:
                root.append(copy_shallow(layer, deep=True))
            ET.ElementTree(root).write(clean, encoding="unicode")
            verify(None, out, jobs, clean, work)


if __name__ == "__main__":
    main()
