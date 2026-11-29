#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""A12: generate camellia_wm's keyboard layout tables from xkeyboard-config.

Drives the host's libxkbcommon (ctypes, no Python bindings needed) over the
installed xkeyboard-config and Compose data -- the tables every Linux desktop
types with -- and writes them out as static Rust:

    camellia_wm/src/layout_data/generated.rs

For each layout in LAYOUTS and each key with a HID usage, the effective
result at each of the eight modifier states (Shift x AltGr x CapsLock) is
recorded as it comes out of xkbcommon's own state machine, so key *types*
(why Caps uppercases `a` but not `1`) are baked into the data and never
re-derived on the device. Dead keys are recorded as such, and the compose
table (dead key + base character, dead key + dead key, dead key alone) is
produced by feeding xkbcommon's compose state, so composition matches Linux
character for character.

Run on a Linux host with libxkbcommon and xkeyboard-config installed
(Arch: `libxkbcommon`, `xkeyboard-config`). Re-run after editing LAYOUTS;
review the golden-test diff in camellia_wm (`layout_data::tests`).

Data licence: xkeyboard-config is MIT/X11 (see the top-level NOTICE).
"""
import ctypes
import ctypes.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "camellia_wm", "src", "layout_data", "generated.rs")

# (xkb layout name, indicator label, title). The label is the *language*
# code every desktop shows -- Greek reads "EL", Swiss German "CH"; the title
# is what the Settings application lists.
LAYOUTS = [
    ("us", "US", "English (US)"), ("gb", "GB", "English (UK)"),
    ("ie", "IE", "Irish"), ("gr", "EL", "Greek"),
    ("de", "DE", "German"), ("at", "AT", "German (Austria)"),
    ("ch", "CH", "German (Switzerland)"), ("fr", "FR", "French"),
    ("be", "BE", "Belgian"), ("es", "ES", "Spanish"), ("it", "IT", "Italian"),
    ("pt", "PT", "Portuguese"), ("nl", "NL", "Dutch"), ("se", "SE", "Swedish"),
    ("no", "NO", "Norwegian"), ("dk", "DK", "Danish"), ("fi", "FI", "Finnish"),
    ("pl", "PL", "Polish"), ("cz", "CZ", "Czech"), ("sk", "SK", "Slovak"),
    ("hu", "HU", "Hungarian"), ("ro", "RO", "Romanian"), ("hr", "HR", "Croatian"),
    ("si", "SL", "Slovenian"), ("tr", "TR", "Turkish"),
]
# The Settings application's copy of the names: it does not link the window
# manager, so the generator writes the list twice from one source.
NAMES_OUT = os.path.join(HERE, "..", "camellia_settings_app", "src", "layout_names.rs")

# Linux evdev keycode -> HID usage (page 7), for the keys a layout can
# redefine: the alphanumeric block, punctuation, space and the ISO extra key.
# Everything else (function, navigation, keypad, modifiers) keeps the
# platform's meaning and is deliberately absent from the tables.
EVDEV_TO_HID = {
    2: 0x1E, 3: 0x1F, 4: 0x20, 5: 0x21, 6: 0x22, 7: 0x23, 8: 0x24, 9: 0x25,
    10: 0x26, 11: 0x27,                       # 1..9, 0
    12: 0x2D, 13: 0x2E,                       # - =
    16: 0x14, 17: 0x1A, 18: 0x08, 19: 0x15, 20: 0x17, 21: 0x1C, 22: 0x18,
    23: 0x0C, 24: 0x12, 25: 0x13,             # q w e r t y u i o p
    26: 0x2F, 27: 0x30,                       # [ ]
    30: 0x04, 31: 0x16, 32: 0x07, 33: 0x09, 34: 0x0A, 35: 0x0B, 36: 0x0D,
    37: 0x0E, 38: 0x0F,                       # a s d f g h j k l
    39: 0x33, 40: 0x34, 41: 0x35,             # ; ' `
    43: 0x31,                                 # backslash (0x32 NonUsHash on ISO)
    44: 0x1D, 45: 0x1B, 46: 0x06, 47: 0x19, 48: 0x05, 49: 0x11, 50: 0x10,
                                              # z x c v b n m
    51: 0x36, 52: 0x37, 53: 0x38,             # , . /
    57: 0x2C,                                 # space
    86: 0x64,                                 # <LSGT>, the ISO 102nd key
}

# Deliberate divergences from xkeyboard-config, applied after generation.
# Each is (layout, HID usage, slot) -> ("dead", variant) | ("char", cp), with
# the variant's compose pairs and standalone form given in SYNTHETIC_DEAD.
#
# * Greek `Shift+W`: xkb puts a duplicate capital sigma there (it is also on
#   `Shift+S`); the Windows Greek layout puts the **dialytika-tonos** dead
#   key there, which is the only way to type ΐ and ΰ in one dead key -- xkb
#   needs dialytika *then* tonos, a three-key sequence. Operator request,
#   2026-09-13.
OVERRIDES = {
    ("gr", 0x1A, 1): ("dead", "DialytikaTonos"),
}
SYNTHETIC_DEAD = {
    # variant: (standalone, [(base, composed), ...])
    "DialytikaTonos": (0x0385, [(0x03B9, 0x0390), (0x03C5, 0x03B0)]),
}

XKB_KEYSYM_DEAD_MIN, XKB_KEYSYM_DEAD_MAX = 0xFE50, 0xFE93
COMPOSE_COMPOSED = 2


class Names(ctypes.Structure):
    _fields_ = [(n, ctypes.c_char_p) for n in ("rules", "model", "layout", "variant", "options")]


def load():
    path = ctypes.util.find_library("xkbcommon")
    if not path:
        sys.exit("libxkbcommon not found; install libxkbcommon and xkeyboard-config")
    lib = ctypes.CDLL(path)
    P, U, I, S = ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_size_t
    sig = {
        "xkb_context_new": (P, [I]),
        "xkb_keymap_new_from_names": (P, [P, ctypes.POINTER(Names), I]),
        "xkb_keymap_unref": (None, [P]),
        "xkb_keymap_mod_get_index": (U, [P, ctypes.c_char_p]),
        "xkb_state_new": (P, [P]),
        "xkb_state_unref": (None, [P]),
        "xkb_state_update_mask": (I, [P, U, U, U, U, U, U]),
        "xkb_state_key_get_one_sym": (U, [P, U]),
        "xkb_keysym_to_utf32": (U, [U]),
        "xkb_utf32_to_keysym": (U, [U]),
        "xkb_keysym_get_name": (I, [U, ctypes.c_char_p, S]),
        "xkb_compose_table_new_from_locale": (P, [P, ctypes.c_char_p, I]),
        "xkb_compose_state_new": (P, [P, I]),
        "xkb_compose_state_feed": (I, [P, U]),
        "xkb_compose_state_get_status": (I, [P]),
        "xkb_compose_state_get_utf8": (I, [P, ctypes.c_char_p, S]),
        "xkb_compose_state_reset": (None, [P]),
    }
    for name, (res, args) in sig.items():
        fn = getattr(lib, name)
        fn.restype, fn.argtypes = res, args
    return lib


def keysym_name(lib, sym):
    buf = ctypes.create_string_buffer(64)
    lib.xkb_keysym_get_name(sym, buf, 64)
    return buf.value.decode()


def dead_variant(name):
    """`dead_doubleacute` -> `DoubleAcute`; `dead_belowdot` -> `BelowDot`."""
    assert name.startswith("dead_"), name
    stem = name[len("dead_"):]
    # A few multi-word stems xkb spells as one word.
    for word in ("double", "below", "above", "inverted", "small", "capital", "long", "currency"):
        stem = stem.replace(word, word + "_") if word in stem and "_" not in stem else stem
    return "".join(part.capitalize() for part in stem.split("_") if part)


def rust_char(cp):
    ch = chr(cp)
    if ch == "'":
        return "'\\''"
    if ch == "\\":
        return "'\\\\'"
    if 0x20 <= cp < 0x7F:
        return f"'{ch}'"
    return f"'\\u{{{cp:04x}}}'"


def main():
    lib = load()
    ctx = lib.xkb_context_new(0)
    if not ctx:
        sys.exit("xkb_context_new failed")

    layouts = []            # (name, label, [(usage, [entry x 8])])
    dead_syms = {}          # keysym -> variant name
    chars = set()           # every codepoint any layout emits (compose bases)

    for name, label, _title in LAYOUTS:
        km = lib.xkb_keymap_new_from_names(ctx, ctypes.byref(Names(b"evdev", b"pc105", name.encode(), None, None)), 0)
        if not km:
            sys.exit(f"xkb_keymap_new_from_names({name}) failed -- is xkeyboard-config installed?")
        st = lib.xkb_state_new(km)
        shift = 1 << lib.xkb_keymap_mod_get_index(km, b"Shift")
        lock = 1 << lib.xkb_keymap_mod_get_index(km, b"Lock")
        # ISO_Level3_Shift (AltGr) is Mod5 under the evdev rules.
        altgr = 1 << lib.xkb_keymap_mod_get_index(km, b"Mod5")
        keys = []
        # Sorted by HID usage: the device looks keys up by binary search.
        for evdev, usage in sorted(EVDEV_TO_HID.items(), key=lambda kv: kv[1]):
            entries = []
            for slot in range(8):
                depressed = (shift if slot & 1 else 0) | (altgr if slot & 2 else 0)
                locked = lock if slot & 4 else 0
                lib.xkb_state_update_mask(st, depressed, 0, locked, 0, 0, 0)
                sym = lib.xkb_state_key_get_one_sym(st, evdev + 8)
                if XKB_KEYSYM_DEAD_MIN <= sym <= XKB_KEYSYM_DEAD_MAX:
                    variant = dead_syms.setdefault(sym, dead_variant(keysym_name(lib, sym)))
                    entries.append(("dead", variant))
                    continue
                cp = lib.xkb_keysym_to_utf32(sym)
                # Control characters (a keysym with no printable form) are
                # left to the platform: `None` forwards untouched.
                if cp == 0 or cp < 0x20 or cp == 0x7F:
                    entries.append(("none", None))
                    continue
                chars.add(cp)
                entries.append(("char", cp))
            for slot in range(8):
                override = OVERRIDES.get((name, usage, slot))
                if override:
                    entries[slot] = override
            if any(kind != "none" for kind, _ in entries):
                keys.append((usage, entries))
        lib.xkb_state_unref(st)
        lib.xkb_keymap_unref(km)
        layouts.append((name, label, keys))

    # Compose: xkbcommon's own table for the C/en_US locale, which is where
    # every dead-key sequence lives.
    table = lib.xkb_compose_table_new_from_locale(ctx, b"en_US.UTF-8", 0)
    if not table:
        sys.exit("no Compose table for en_US.UTF-8 (is the X11 locale data installed?)")
    cst = lib.xkb_compose_state_new(table, 0)
    buf = ctypes.create_string_buffer(32)

    def composed(first_sym, second_sym):
        lib.xkb_compose_state_reset(cst)
        lib.xkb_compose_state_feed(cst, first_sym)
        lib.xkb_compose_state_feed(cst, second_sym)
        if lib.xkb_compose_state_get_status(cst) != COMPOSE_COMPOSED:
            return None
        lib.xkb_compose_state_get_utf8(cst, buf, 32)
        text = buf.value.decode()
        return ord(text) if len(text) == 1 else None

    compose = []            # (dead variant, base cp, composed cp)
    compose_dead = []       # (dead variant, dead variant, composed cp)
    alone = []              # (dead variant, cp)
    space = lib.xkb_utf32_to_keysym(0x20)
    for sym, variant in sorted(dead_syms.items(), key=lambda kv: kv[1]):
        cp = composed(sym, space)
        if cp is None:
            # xkb's own behaviour for such a key (Greek psili/dasia at level 3)
            # is a cancelled sequence: nothing is emitted. Absent from
            # DEAD_ALONE means exactly that on the device.
            print(f"note: dead key {variant} has no standalone form (emits nothing alone)")
        else:
            alone.append((variant, cp))
        for base in sorted(chars):
            if base == 0x20:
                continue
            cp = composed(sym, lib.xkb_utf32_to_keysym(base))
            if cp is not None:
                compose.append((variant, base, cp))
        for sym2, variant2 in sorted(dead_syms.items(), key=lambda kv: kv[1]):
            cp = composed(sym, sym2)
            if cp is not None:
                compose_dead.append((variant, variant2, cp))

    for variant, (standalone, pairs) in SYNTHETIC_DEAD.items():
        alone.append((variant, standalone))
        compose.extend((variant, base, cp) for base, cp in pairs)
    variants = sorted(set(dead_syms.values()) | set(SYNTHETIC_DEAD))
    lines = []
    w = lines.append
    w("// Copyright 2026 The Camellia Contributors. All rights reserved.")
    w("// Use of this source code is governed by a BSD-style license that can be")
    w("// found in the LICENSE file.")
    w("")
    w("// GENERATED by third_party_patches/gen_camellia_layouts.py -- do not edit.")
    w("// Source: xkeyboard-config + the en_US.UTF-8 Compose table, as resolved by")
    w("// libxkbcommon on the host. See documentation/a12_keyboard_layouts.md.")
    w("")
    w("use super::{Layout, Output::{Char as C, Dead as D, None as N}};")
    w("")
    w("/// Every dead key the shipped layouts use, named after its keysym.")
    w("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]")
    w("pub enum DeadKey {")
    for v in variants:
        w(f"    {v},")
    w("}")
    w("")
    w("use DeadKey::*;")
    w("")
    w("/// The shipped layouts, in the order the Settings application lists them.")
    w("pub static LAYOUTS: &[Layout] = &[")
    for name, label, keys in layouts:
        w(f"    Layout {{ name: \"{name}\", label: \"{label}\", keys: &[")
        for usage, entries in keys:
            cells = []
            for kind, val in entries:
                if kind == "none":
                    cells.append("N")
                elif kind == "dead":
                    cells.append(f"D({val})")
                else:
                    cells.append(f"C({rust_char(val)})")
            w(f"        (0x{usage:02x}, [{', '.join(cells)}]),")
        w("    ] },")
    w("];")
    w("")
    w("/// Dead key + base character -> composed character.")
    w("pub static COMPOSE: &[(DeadKey, char, char)] = &[")
    for v, base, cp in compose:
        w(f"    ({v}, {rust_char(base)}, {rust_char(cp)}),")
    w("];")
    w("")
    w("/// Dead key + dead key -> character (e.g. acute, acute -> the acute accent).")
    w("pub static COMPOSE_DEAD: &[(DeadKey, DeadKey, char)] = &[")
    for v, v2, cp in compose_dead:
        w(f"    ({v}, {v2}, {rust_char(cp)}),")
    w("];")
    w("")
    w("/// A dead key followed by something it cannot compose with: its standalone form.")
    w("pub static DEAD_ALONE: &[(DeadKey, char)] = &[")
    for v, cp in alone:
        w(f"    ({v}, {rust_char(cp)}),")
    w("];")
    w("")
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))
    names = []
    w = names.append
    w("// Copyright 2026 The Camellia Contributors. All rights reserved.")
    w("// Use of this source code is governed by a BSD-style license that can be")
    w("// found in the LICENSE file.")
    w("")
    w("// GENERATED by third_party_patches/gen_camellia_layouts.py -- do not edit.")
    w("// The shipped keyboard layouts, in the order the Layouts section offers")
    w("// them: (xkb name, indicator label, title). The tables themselves are in")
    w("// camellia_wm/src/layout_data/generated.rs, from the same run.")
    w("")
    w("pub const LAYOUTS: &[(&str, &str, &str)] = &[")
    for name, label, title in LAYOUTS:
        w(f'    ("{name}", "{label}", "{title}"),')
    w("];")
    w("")
    with open(NAMES_OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(names))
    total_keys = sum(len(k) for _, _, k in layouts)
    print(f"wrote {OUT}: {len(layouts)} layouts, {total_keys} key rows, "
          f"{len(variants)} dead keys, {len(compose)} compose pairs, "
          f"{len(compose_dead)} dead pairs")


if __name__ == "__main__":
    main()
