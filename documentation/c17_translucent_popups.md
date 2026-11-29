# C17 — Translucent popups

**Status: DONE — built and tested 2026-10-25 (§5).** Epic C, after C11
([c11_camellia_retune.md](c11_camellia_retune.md)).

## 1. Goal

Popups, menus, notifications and the launcher **slightly translucent (92%)**,
for elegance (operator, 2026-10-25). There is no blur on Fuchsia, so a faint
trace of what is behind shows through.

**Non-goals:**
- A frosted, blurred look (H3/W0).
- Translucent app windows.

## 2. What was found

1. **libcosmic's frosted model is the wrong lever.** cosmic-theme applies its
   frosted alpha to every container theme-wide. `Core::frosted` turns it on
   only with Wayland's `auto_blur`, which Fuchsia never sets. Using it would
   mean fork surgery, and would make app windows translucent too.
2. **The WM already owns every popup's opacity.** A popup's root transform
   fades 0 → 1 (A8 §9.2), with the shadow and the client viewport as its
   children. The launcher, a toggleable shell surface, fades the same way.
3. **The shadow is already right for translucent content.** C3 bakes the
   texture as the blurred silhouette *minus the caster*, so no ink lies under
   a popup's own shape, corners included. The roadmap entry's concern about
   solid corner cells was settled long ago for D2's fades.
4. **Units.** Flatland blends in linear light (C0). Light text on a dark popup
   over a white window holds 4.5:1 only while at least ~86% of the popup's
   light is its own. Read perceptually, 0.92 would be 0.83 linear and fail;
   read linearly it gives 6.4:1.

## 3. Design

- **Configuration:** `popup.opacity`, linear, packaged at **0.92**. It is a
  config value like `panel.opacity`, offered in Settings (Appearance, Desktop)
  from 0.5 to 1.
- **WM:**
  - each popup's **viewport** transform carries the opacity, set at creation;
  - the fade stays on the root, so the two multiply (Flatland's opacity
    composes down the tree) and the shadow keeps its full strength;
  - the launcher's viewport carries it the same way;
  - a configuration change re-applies it to every live popup and toggleable
    surface;
  - one `SetOpacity` per surface, no raster.
- **Observability:** WM Inspect `theme/popup_opacity_percent`.
- **Lint (C10):** `C-popup` holds each theme's popup text (the header's `on`
  over its `base`) to 4.5:1 with the whole popup at the packaged opacity over
  a black and a white backdrop, mixing luminance linearly as Flatland does.
  The spec sheet gains a Popup column.

## 4. Performance and security

One `SetOpacity` per popup at creation and per configuration change. No
route or capability changes.

## 5. Close-out (2026-10-25)

**The lint** at 0.92: popup text holds 6.20 (cosmic-dark), 5.57
(cosmic-light), 6.46 (camellia-dark) and 6.30 (camellia-light) against the
worst backdrop.

**Goldens:** the four popup scenarios changed on purpose and were
re-blessed after inspecting each before/after: `toast/card`, `launcher`
(`field_left`, `field_right`, `rows`), `dock_label/label` and
`dock_menu/menu`. Over the harness's mid-grey desktop, the dark surfaces lift
visibly (linear blending lets the grey through), while text and icons stay
crisp. `dock_label` also checks the applied opacity
(`theme/popup_opacity_percent` = 92).

**Shadows needed nothing** (§2.3).
