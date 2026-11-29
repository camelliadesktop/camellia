# C4 — Focus signalling without translucency

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C4**. Depends: B5 (done),
C0 (policy), C5 (the ring). Feeds D4.

> **The premise below was reversed on 2026-08-25 by the product owner.**
> Camellia does **not** do translucent chrome or an inactive dim. A window that
> is not focused says so by the **colour of its ring**, and nothing else moves.
> Sections 1-7 are the superseded plan, kept because their verified platform
> facts still constrain any future overlay; **[section 8](#8-the-decision-no-translucency-2026-08-25)
> is the design that was built.**

## 1. Goals & Non-Goals

**Goals**

- Configurable active/inactive window opacity and translucent chrome via
  Flatland `SetOpacity` — GPU, zero repaint cost — replacing any remaining
  baked-alpha styling, per C0 decision 3 (**one effect, one layer**).
- All opacity constants are *perceptual* values in TOML/theme, converted at
  the single C0 helper (`perceptual_to_linear_alpha`).

**Non-Goals**

- No blur-backed translucency (H3/W0) — this is plain alpha over whatever is
  behind. No per-app opacity API (config/theme only; an app-facing request
  would be E0 scope if ever wanted).

## 2. Architecture

```
TOML/theme (A4/G3a):                     applied at (all existing seams):
 [theme]
 inactive_window_opacity = 0.9   ──►  focus change → SetOpacity on the
 chrome_opacity          = 0.95        unfocused window's root transform
 (perceptual)                          (extends the landed B5 focus-dim,
        │                              which already drives opacity on the
        ▼ C0::perceptual_to_linear     title tile — verified chrome_tile.rs
   linear alpha for Flatland           set_opacity) and on C3's shadow / C5's
                                       ring via the shared frame transform
```

**The group-opacity caveat (verified, flatland.fidl:676-679):** Flatland
applies a transform's opacity **to each child individually**, not as group
opacity — overlapping children double-darken. Design rule: within one window,
opacity-carrying surfaces (title tile, body viewport, ring, shadow) must not
overlap; they are geometrically adjacent by construction (B3 layout). Any
future overlapping chrome element must carry its own opacity, not inherit.
Recorded as a standing constraint for C5/C7 overlays.

## 3. Design decisions

1. **Whole-window inactive dim** applies to the window root transform
   (body + chrome dim together — the macOS look); shadow keeps its own C3
   opacity (already lower for unfocused) and is excluded from the window
   root's subtree for this reason (it hangs off the frame transform —
   geometry shared, opacity independent).
2. **Client alpha passes through:** the runtime's client image must be
   SrcOver-blended (shared verification item with C2 §2a).
3. **Transitions are D4's** — C4 lands the static endpoints; D4 tweens
   between them through the C0 helper.

## 4. API & Protocol / 5. Performance / 6. Security

No FIDL, no manifest changes. Performance: `SetOpacity` calls only on state
change, no-op-guarded like the existing B5 cached ops; zero raster, zero
allocations. Security: none (config-driven only; TOML values clamped to
[0,1] at parse).

## 7. Automated testing instructions

Unit (`--test-filter opacity`):

1. Config parse: values clamp to [0,1]; missing keys default to 1.0
   (opaque = today's behavior, so C4 is opt-in via config).
2. Conversion: TOML perceptual 0.9 reaches the Flatland call as
   `0.9^2.2` (through the C0 helper — integration of the two modules).
3. Focus flip: extends B5's `chrome_diff` tests — focus change with C4
   active is still transform/opacity-only (no redraw), and emits opacity ops
   for exactly the two affected windows.
4. Non-overlap invariant: a debug assertion/pure check that the per-window
   opacity-carrying rects (title, body, ring slices) are pairwise disjoint —
   unit-tested against the layout for floating and snapped states (guards
   the §2 double-darken caveat).

On-FEMU QA / B8: the C0 ramp goldens (this is the "first consumer" that
renders them — see c0_color_blend_policy.md §6); inactive window visibly
dimmed per config; `ffx inspect` shows no `chrome_redraws_total` movement on
focus flicks; TOML live-reload restyles without relaunch.

---

# 8. The decision: no translucency (2026-08-25)

## 8.1 What changed and why it is the better design

The requirement is now: **an unfocused window is signalled by its ring turning
grey.** No translucent titlebar, no translucent chrome, no whole-window
inactive dim. The header background keeps one colour in both states.

That is not a smaller version of §1 — it is the opposite conclusion, and three
things already on the record support it:

1. **Flatland has no group opacity.** `flatland.fidl:666-674` is explicit:
   "opacity is applied to each child individually... This may result in a very
   different effect." §2 recorded this as a caveat to design *around*; it is
   better read as a warning that whole-window translucency does not compose.
   Every overlapping pair inside a window — ring over titlebar, shadow under
   body — would double-darken, and each new chrome element would have to be
   audited for overlap forever. §2's mitigation ("opacity-carrying surfaces
   must not overlap") was already false by C5: the ring is drawn *over* the
   titlebar's outer edge by design.
2. **The one place a dim was actually tried, it read backwards.** B5 dimmed an
   unfocused titlebar to 0.82. Once the header background became `#1B1B1B`
   (§C2 §11), that dim composited *lighter* than the focused header over an
   empty desktop — the unfocused window looked brighter. Removed the same day.
   A translucency cue is only legible against a known backdrop, and a window
   manager does not have one.
3. **Colour already carries focus everywhere else.** C2 §11 made the title text
   and control glyphs accent-when-focused and grey-when-not, matching
   libcosmic. A ring that greys out is the same rule applied to the one
   remaining surface, so the whole desktop signals focus one way instead of two.

## 8.2 What was built

**One change of substance:** the ring's per-set opacity stops being a
translucency knob and becomes pure set-selection.

```
before   ring_opacity(focused) = (linear(ring_opacity_focused), 0)   # 1.0 / 0.7
                              or (0, linear(ring_opacity_muted))     # -> 0.45 linear
after    ring_opacity(focused) = (1.0, 0.0) or (0.0, 1.0)
```

The two co-located slice sets are *different colours*, so lighting exactly one
of them fully is what makes the ring change colour. **D4's crossfade is
unaffected** — it tweens between `(1, 0)` and `(0, 1)`, which is a colour
dissolve, not a fade to translucent. That is the same seam C5 left, and it
still works because the sets have byte-identical alpha (C5 §7.2).

`ring_muted_color` becomes **`#6E6E6E`** — deliberately the *same* value as
`unfocused_color`, the grey C2 §11 gives unfocused title text and control
glyphs. One grey means one idea: **this window is not focused.**

Removed from the theme: `ring_opacity_focused`, `ring_opacity_muted`. Never
added: `inactive_window_opacity`, `chrome_opacity`.

## 8.3 What stays translucent, and why that is not a contradiction

- **The drop shadow (C3).** A shadow is translucent by definition; it is a
  depth cue, not chrome with a see-through effect. Unchanged.
- **The drag-to-edge snap preview (A6).** A transient overlay showing where a
  window will land, not a window surface.
- **`handle_glow_opacity` (C7).** A hover highlight, still unrendered. Since
  the 2026-08-27 scope cut (C7 §10) it is **not** drawn onto the ring — the ring
  edge glow was dropped — but onto the window controls, as a translucent chip
  under the icon (C8). Either way it is a mark composited *over* chrome, never
  chrome made see-through.

The distinction the design now holds: **Camellia composites translucent things
that are meant to be seen through (shadows, previews, glows). It does not make
opaque things translucent to mean something.**

## 8.4 Testing

Unit (`--test-filter ring_opacity`): exactly one set is lit and it is lit
**fully** — the pair is always `(1, 0)` or `(0, 1)`, never anything between,
which is the assertion that would fail if a translucency knob came back. The
existing C5 gating and band tests are unchanged.

On-FEMU: an unfocused window's ring is grey and **solid** — the same grey as
its titlebar's text and glyphs — over both the desktop and another window;
focusing it turns the ring accent with no change in its opacity, and the header
background does not move in either direction.
