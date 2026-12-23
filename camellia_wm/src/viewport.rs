// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use anyhow::Error;
use fidl_fuchsia_ui_composition as ui_comp;

use crate::grabs::{Grab, ResizeEdge};
use crate::layout::{Placement, Rect, TileId, WindowMode};
use crate::render::control_icons::WindowControl;
use crate::render::decorations::{self, DecorationMode};
use crate::render::hover::{self, ChromeMetrics, HitWindow, HoverTarget};
use crate::wm::CamelliaWm;

/// Visual configuration for chrome. Phase 4-θ will load this from
/// `/data/camellia.toml`; for now we compile in sensible defaults.
#[derive(Clone, Copy, Debug)]
pub struct ChromeConfig {
    /// Height in pixels of the title-bar strip above each tile.
    pub title_bar_height: u32,
    /// Edge of the square **button** each window control occupies (hit target
    /// and highlight area). libcosmic uses 32.
    pub close_button_size: u32,
    /// Edge of the **glyph** drawn centred inside that button. libcosmic uses
    /// 16 — the design box the icons are authored in.
    pub control_icon_size: u32,
    /// Pixel inset of the close button from the right/top of the strip.
    pub close_button_inset: u32,
    /// C2: pixels between two adjacent window controls. Loaded from
    /// `[theme] control_spacing`.
    pub control_spacing: u32,
    /// C2: corner radius in pixels applied to WM-owned chrome. Loaded from
    /// `[theme] corner_radius`; `0` disables rounding.
    pub corner_radius: u32,
    /// C3: downward offset of a floating window's drop shadow. Loaded from
    /// `[theme] shadow_offset_y`.
    pub shadow_offset_y: i32,
    /// C5: width of the accent border ring. Loaded from `[theme] ring_width`;
    /// defaults to `floating_border` so the ring exactly fills the gutter a
    /// floating window already reserves.
    pub ring_width: u32,
    /// Padding between the accent ring and the start of the title text.
    /// Loaded from `[theme] title_padding`.
    pub title_padding: u32,
    /// C6: depth of a client-decorated window's top drag band. Loaded from
    /// `[theme] csd_drag_band`.
    pub csd_drag_band: u32,
    /// Border thickness in pixels drawn around floating windows; also the
    /// *visual* width of the edge band that starts a resize grab.
    pub floating_border: u32,
    /// C7: extra pixels inward of the border that still start a resize, so the
    /// logical grab target is larger than the visual ring. Loaded from
    /// `[theme] grab_margin`.
    pub grab_margin: u32,
    /// G4b: the resize bands' reach outside the window, the top band's depth
    /// inside it, and each corner's arm. `[theme] grab_outset`,
    /// `grab_top_inset`, `corner_reach`.
    pub grab_outset: u32,
    pub grab_top_inset: u32,
    pub corner_reach: u32,
    /// C7: pixels of travel past a hover region's edge before the hover
    /// tracker reports leaving it. Loaded from `[theme] hover_hysteresis`.
    pub hover_hysteresis: u32,
}

/// C2 default corner radius, in pixels. Matches libcosmic's own window radius,
/// `radius_s + 4` (`theme/style/iced.rs`); since C11 camellia-dark's `radius_s`
/// is 6, so a Camellia-decorated window and a libcosmic CSD window curve
/// identically with no provider too. A theme overrides it (`window_radius`).
pub const DEFAULT_CORNER_RADIUS: u32 = 10;

impl Default for ChromeConfig {
    fn default() -> Self {
        Self {
            title_bar_height: 47,
            close_button_size: 32,
            control_icon_size: 16,
            close_button_inset: 7,
            control_spacing: hover::DEFAULT_CONTROL_SPACING,
            title_padding: hover::DEFAULT_TITLE_PADDING,
            csd_drag_band: hover::DEFAULT_CSD_DRAG_BAND,
            corner_radius: DEFAULT_CORNER_RADIUS,
            shadow_offset_y: 4,
            ring_width: 4,
            floating_border: 4,
            grab_margin: hover::DEFAULT_GRAB_MARGIN,
            grab_outset: hover::DEFAULT_GRAB_OUTSET,
            grab_top_inset: hover::DEFAULT_GRAB_TOP_INSET,
            corner_reach: hover::DEFAULT_CORNER_REACH,
            hover_hysteresis: hover::DEFAULT_HOVER_HYSTERESIS,
        }
    }
}

impl ChromeConfig {
    /// The pure-geometry view of this config, handed to
    /// [`crate::render::hover`] — the single hit truth both the press path and
    /// the hover path measure against (C7 §8).
    pub fn metrics(&self) -> ChromeMetrics {
        ChromeMetrics {
            title_bar_height: self.title_bar_height,
            close_button_size: self.close_button_size,
            control_icon_size: self.control_icon_size,
            close_button_inset: self.close_button_inset,
            control_spacing: self.control_spacing,
            ring_width: self.ring_width,
            title_padding: self.title_padding,
            csd_drag_band: self.csd_drag_band,
            floating_border: self.floating_border,
            grab_margin: self.grab_margin,
            grab_outset: self.grab_outset,
            grab_top_inset: self.grab_top_inset,
            corner_reach: self.corner_reach,
            hover_hysteresis: self.hover_hysteresis,
        }
    }

    /// C5a: the body viewport's offset **inside** its window's frame
    /// transform.
    ///
    /// It depends only on the mode and the theme — never on the window's
    /// position or size — which is the property that makes a move one
    /// `SetTranslation` on the frame. [`Self::viewport_rect_for`] remains the
    /// authority on the absolute rect; a unit test pins the two together, so
    /// they cannot drift.
    pub fn viewport_local_offset(&self, mode: WindowMode, d: DecorationMode) -> (i32, i32) {
        let title_h = decorations::title_strip_height(self.metrics(), d) as i32;
        // Both modes inset alike (see `viewport_rect_for`); the C5a test that
        // pins this against `viewport_rect_for` is what catches the two
        // drifting apart.
        let _ = mode;
        (self.floating_inset(d) as i32, title_h)
    }

    /// How far a window's client area is inset from its cell on the left,
    /// right and bottom -- floating **and**, since C8's QA, tiled (see
    /// `viewport_rect_for`).
    ///
    /// **`floating_border` for SSD, zero for CSD**, and the asymmetry is the
    /// point. An SSD client sits *inside* the gutter the ring fills. A
    /// client-decorated one fills the whole cell and the ring is drawn *over*
    /// its outer edge — which is already what happens along its top edge,
    /// where C6 leaves no title strip.
    ///
    /// Making the other three sides agree is not tidiness. libcosmic rounds its
    /// window's corners about **its own** origin, and the WM rounds the ring
    /// about the **cell** origin; while those differed by `floating_border` the
    /// two arcs did not nest, and a one-pixel crescent of desktop showed
    /// through between the ring's inner edge and the client's content. With one
    /// origin the ring's outer arc *is* the client's arc, so the band always
    /// lands on opaque pixels.
    pub fn floating_inset(&self, d: DecorationMode) -> u32 {
        match d {
            DecorationMode::Ssd => self.floating_border,
            // CSD fills its cell (C6 §10); so does a fullscreen window, which
            // owns the display outright.
            DecorationMode::Csd | DecorationMode::None => 0,
        }
    }

    /// The client area inside a window at `r`.
    ///
    /// C6: a **client-decorated** window's title strip is zero-height, so it
    /// gets those pixels for its own headerbar rather than a hidden-but-
    /// reserved strip (design decision 2).
    pub fn viewport_rect_for(&self, r: Rect, mode: WindowMode, d: DecorationMode) -> Rect {
        let title_h = decorations::title_strip_height(self.metrics(), d);
        // The inset is the same in both modes since C8's QA (2026-09-12). A
        // tiled SSD window used to fill its cell, and C5 draws its ring
        // *inward* over whatever is there -- so at each bottom corner the
        // client's pixels showed in the notch outside the ring's arc, exactly
        // the bleed C6 §10 fixed for CSD windows the other way round. A
        // floating window never showed it because this inset kept the client
        // inside the gutter the ring fills; a tiled one wants the same gutter,
        // for the same ring. (The inset is `ring_width`, and the deepest point
        // of a corner notch is `r * (1 - 1/sqrt 2)` -- 3.5 px at the default
        // radius 12 -- so a 4 px ring covers it with nothing to spare; a wider
        // radius at the same ring width would need the notch masked instead.)
        let _ = mode;
        let b = self.floating_inset(d);
        Rect {
            x: r.x + b as i32,
            y: r.y + title_h as i32,
            w: r.w.saturating_sub(b * 2),
            h: r.h.saturating_sub(title_h + b),
        }
    }
}

/// Chrome region under a pointer position.
#[derive(Debug)]
pub(crate) enum ChromeHit {
    /// One of the C2 window controls (minimize / maximize / close).
    Control(TileId, WindowControl),
    /// Title bar of a window. Tiled → focus; floating → focus + move grab.
    TitleBar(TileId),
    /// A floating window's resize edge/corner → resize grab.
    ResizeEdge(TileId, ResizeEdge),
}

/// Project a [`HoverTarget`] onto the chrome-only view the press path takes.
/// `None` for a body or the desktop: the WM owns no pixels there.
pub(crate) fn chrome_hit(target: &HoverTarget) -> Option<ChromeHit> {
    match target {
        HoverTarget::Control(id, control) => Some(ChromeHit::Control(id.clone(), *control)),
        HoverTarget::Title(id) => Some(ChromeHit::TitleBar(id.clone())),
        HoverTarget::RingEdge(id, edge) => Some(ChromeHit::ResizeEdge(id.clone(), *edge)),
        HoverTarget::Body(_) | HoverTarget::Desktop => None,
    }
}

/// C21: the display corners' id in `motion.stack`. Not a window, a shell
/// surface or a popup, so never a pointer target.
const DISPLAY_CORNERS: &str = "wm:display_corners";

impl CamelliaWm {
    pub(crate) fn viewport_rect_for_rect(
        &self,
        r: Rect,
        mode: WindowMode,
        d: DecorationMode,
    ) -> Rect {
        self.chrome.viewport_rect_for(r, mode, d)
    }

    pub(crate) fn viewport_rect_for(&self, p: &Placement) -> Rect {
        self.viewport_rect_for_rect(p.rect, p.mode, self.effective_decorations_of(&p.id))
    }

    /// Whether this window is playing D2's closing fade: on screen, and owed
    /// nothing but its teardown.
    pub(crate) fn is_closing(&self, id: &TileId) -> bool {
        self.motion.transitions.get(id).is_some_and(|t| t.kind.defers_teardown())
    }

    /// C6: the hit list, front first, with each window's decoration mode
    /// filled in. The pure layout engine supplies geometry and mode; only the
    /// WM knows who draws the titlebar.
    ///
    /// The order is the scene's own (`motion.stack`, which `restack` attached
    /// to Flatland), read front to back, so what takes a press is what is
    /// drawn there: a popup over its parent, `overlay` over everything else,
    /// a raised toast over every window, a **fullscreen window (and its
    /// dialog) over `top`** -- the panel and its menus -- and `top` over the
    /// other windows. It was a list of its own before, popups then
    /// `top`/`overlay` then windows, and a fullscreen browser's address bar
    /// sent every press to the panel hidden under it.
    ///
    /// The targets are the popups whose view has resolved, the shell
    /// surfaces that take the pointer and the workspace's windows that are not
    /// closing. Since G4 the WM owns an infinite hit region, so a surface
    /// missing from this list receives no pointer events at all -- not "its
    /// own", none (E1 design ~7.1).
    ///
    /// D2: a closing window is un-interactive **immediately** -- only its
    /// teardown waits for the fade. It stays in the model until
    /// `remove_tile`, so without this filter it is still hit-testable while
    /// it fades: a press would raise a window on its way out, and the
    /// pointer router would open a fresh injection stream into a device
    /// whose stream the close already ended (a Scenic `double-add`, which
    /// is a protocol violation and closes that injector's channel).
    pub(crate) fn hit_windows(&self) -> Vec<HitWindow> {
        let curtain = self.curtain();
        let mut out = Vec::with_capacity(self.motion.stack.len());
        for id in self.motion.stack.iter().rev() {
            let hit = self
                .popup_hit_window(id, curtain)
                .or_else(|| self.shell_hit_window(id, curtain))
                .or_else(|| {
                    // U5: no window is a target behind the curtain. The
                    // stack holds none then (`layout_tiles` places none),
                    // but the hit list does not lean on that.
                    if !curtain.places_windows() {
                        return None;
                    }
                    let (rect, mode) = self.model.hit_info(id)?;
                    if self.is_closing(id) {
                        return None;
                    }
                    Some(HitWindow::new(id.clone(), rect, mode, self.effective_decorations_of(id)))
                });
            out.extend(hit);
        }
        out
    }

    /// The scene's z-order: everything attached to the viewports parent,
    /// bottom to top, from [`crate::layout::shell::stack_order`] over the
    /// windows' order (`motion.window_stack`, from `layout_tiles`), the shell
    /// bands, the popup chains and the raised toasts. Kept as ids in
    /// `motion.stack`, which the pointer hit list reads, and attached to
    /// Flatland when `apply` asks for a reorder or a popup is up.
    ///
    /// Called by `layout_tiles` and when a popup is embedded: a new popup is
    /// attached on top of everything, and left there it would draw over a
    /// fullscreen window or the launcher while the hit list, reading
    /// `motion.stack`, sent the press to what it covers.
    pub(crate) fn restack(&mut self, apply: bool) -> Result<(), Error> {
        let windows: Vec<(TileId, bool)> = self
            .motion
            .window_stack
            .iter()
            .map(|id| (id.clone(), self.model.in_fullscreen_band(id)))
            .collect();
        let mut shell = self.shell_band_ids();
        // C21: the display corners are the last `top` entry (the band sort
        // is stable): over the panel and every window, under a fullscreen
        // window, which covers them square, and under `overlay`.
        if self.visuals.display_corners.is_some() {
            shell.push((crate::layout::Layer::Top, TileId(DISPLAY_CORNERS.to_string())));
        }
        let stack = crate::layout::shell::stack_order(
            &shell,
            &windows,
            &self.popups.tree.chain_pairs(),
            &self.raised_popups(),
        );
        if apply || !self.popups.surfaces.is_empty() {
            // Every child named here must be attached: a `RemoveChild` of a
            // detached child closes the Flatland session (D5 SS9.1). Windows
            // are asked; shell surfaces, popups and the corners are attached
            // for as long as they exist.
            let mut attach: Vec<ui_comp::TransformId> =
                stack.iter().filter_map(|id| self.stacked_transform(id)).collect();
            if self.curtain().covers_session() && self.backdrop.curtain_fill_attached {
                let greeter = self.greeter_transform();
                let at = crate::curtain::fill_slot(&attach, greeter.as_ref());
                let on_top = at == attach.len();
                if on_top {
                    log::info!("U5: no greeter on screen; the curtain's fill is over everything");
                }
                attach.insert(at, self.backdrop.curtain_fill.transform_id.clone());
                self.inspect.record_curtain(true, self.backdrop.curtain_fill_attached, on_top);
            }
            for transform_id in &attach {
                let _ = self.flatland.remove_child(&self.viewports_transform_id, transform_id);
            }
            for transform_id in &attach {
                self.flatland.add_child(&self.viewports_transform_id, transform_id)?;
            }
        }
        self.motion.stack = stack;
        Ok(())
    }

    /// The Flatland transform behind an id of `motion.stack`, if it is
    /// attached.
    fn stacked_transform(&self, id: &TileId) -> Option<ui_comp::TransformId> {
        if let Some(popup) = self.popups.surfaces.get(id) {
            return Some(popup.transform_id);
        }
        if let Some(frame) = self.visuals.frames.get(id) {
            return frame.is_attached().then_some(frame.transform_id);
        }
        if id.0 == DISPLAY_CORNERS {
            return self.visuals.display_corners.as_ref().map(|c| c.transform_id);
        }
        self.shell_transform_id(id)
    }

    /// The chrome regions of a floating window that must reach the WM as
    /// pointer hit regions: the move band plus the four resize bands, which
    /// since G4b reach `grab_outset` outside the window (section 11).
    ///
    /// Measured with the same metrics [`hover::resize_edge_at`] classifies
    /// against, so the WM actually receives events wherever it would classify
    /// one. (Under the G4 interposer the WM owns an infinite hit region and
    /// these no longer gate delivery, but they remain correct and are the
    /// fallback when the injector capability is absent.) The corner arms lie
    /// inside these strips.
    pub(crate) fn floating_hit_rects(&self, cell: Rect, d: DecorationMode) -> Vec<Rect> {
        let m = self.chrome.metrics();
        let o = m.grab_outset;
        let side = m.grab_band().min(cell.w / 2);
        let bottom_depth = m.grab_band().min(cell.h / 2);
        let top = m.grab_top_inset.min(cell.h / 2);
        let grown = hover::grab_rect(cell, m);
        let right = cell.x.saturating_add(cell.w as i32);
        let bottom = cell.y.saturating_add(cell.h as i32);
        vec![
            hover::move_band_rect(cell, m, d),
            Rect { x: grown.x, y: grown.y, w: grown.w, h: o.saturating_add(top) },
            Rect { x: grown.x, y: grown.y, w: o.saturating_add(side), h: grown.h },
            Rect {
                x: right.saturating_sub(side as i32),
                y: grown.y,
                w: o.saturating_add(side),
                h: grown.h,
            },
            Rect {
                x: grown.x,
                y: bottom.saturating_sub(bottom_depth as i32),
                w: grown.w,
                h: o.saturating_add(bottom_depth),
            },
        ]
    }

    /// Report which chrome region (if any) the point `(x, y)` lies in.
    ///
    /// A thin adapter over [`hover::classify`]: a press and a hover resolve
    /// through the same function, so they cannot disagree (C7 §8). A hit on a
    /// window's *body* is not chrome and yields `None` here — under the G4
    /// interposer that case is re-injected into the child instead
    /// ([`crate::render::injection`]).
    pub(crate) fn hit_chrome(&self, x: f32, y: f32) -> Option<ChromeHit> {
        let windows = self.hit_windows();
        chrome_hit(&hover::classify(&windows, self.chrome.metrics(), x as i32, y as i32))
    }

    pub(crate) fn redraw_chrome(&mut self) -> Result<(), Error> {
        fuchsia_trace::duration!("camellia", "redraw_chrome");
        let root = self.root_rect();
        let placements = self.model.arrange(root);
        self.visuals.chrome_layer.apply(&self.flatland)?;
        self.metrics.on_chrome_redraw();
        self.metrics.chrome_tiles = self.visuals.chrome_tiles.len() as u64;
        // D4: notice any focus change *before* the reconcilers read the level,
        // so a change and its first animated frame land in the same present.
        self.sync_focus_levels(&placements);
        self.reconcile_chrome_tiles(&placements)?;
        self.reconcile_shadows(&placements)?;
        self.reconcile_rings(&placements)?;
        self.sync_window_inspect(&placements);
        self.queue_present();
        Ok(())
    }

    /// Apply the combined tiling + floating arrangement to Flatland:
    /// translate/size each child viewport, stack floating windows above
    /// the tiling grid (child order), re-rasterize chrome, and publish
    /// the chrome hit regions. (Named `layout_tiles` for continuity with
    /// the call sites; it now lays out floating windows too.)
    pub(crate) fn layout_tiles(&mut self) -> Result<(), Error> {
        fuchsia_trace::duration!("camellia", "layout_tiles");
        let layout_start = zx::MonotonicInstant::get().into_nanos();
        let root = self.root_rect();
        if root.w == 0 || root.h == 0 {
            return Ok(());
        }
        // A6 + E1: a managed window's rect is a function of the work area and
        // the display, and **both can change without the window being
        // touched** -- a shell surface appearing or dying, or its exclusive
        // zone being edited live, moves the work area under every maximized and
        // snapped window on screen. Re-derived here, before the arrange, for
        // the same reason D4's `sync_focus_levels` watches the model from
        // inside this function: it gives the property one owner and no call
        // sites to forget.
        let display_rect = self.display_rect();
        self.model.reapply_managed_geometry(root, display_rect);
        // U5: behind the curtain no window is placed, so every frame is
        // detached (B12a); lifting it places each one where the unchanged
        // model says, which is where it was.
        let placements =
            if self.curtain().places_windows() { self.model.arrange(root) } else { Vec::new() };

        // The desktop backdrop covers the whole display, not the work area:
        // struts reserve space for shell surfaces, they do not expose bare
        // root. One no-op-guarded call, so this costs nothing per layout.
        let display = self.display_rect();
        let bg = self.backdrop.desktop_color;
        let _ = self.backdrop.desktop_background.set(&self.flatland, bg, display.w, display.h);
        // C21: the display's corners follow its size and the (scaled) radius.
        // No-op-guarded like the backdrop.
        let radius = self.config.display.corner_radius;
        if let Some(corners) = self.visuals.display_corners.as_mut() {
            let _ = corners.set(&self.flatland, display.w, display.h, radius);
        }

        // Z-order: Flatland draws children in attachment order, so to realize
        // the layout's bottom-to-top order (floating above tiled, and A7 shell
        // bands above/below the App band) we detach every window and reattach in
        // placement order. Since C5a each window contributes exactly **one**
        // child — its frame transform — and the within-window order (shadow,
        // body, title, ring) is fixed once at insert as that frame's children.
        // A lower window's chrome therefore cannot draw over an upper window,
        // by construction rather than by interleaving. Only needed when order
        // can differ from insertion order (something floats or a non-App band
        // is present).
        // D2e: a swap wants the carried window attached after the one it is
        // displacing, which needs a reorder even in pure tiling mode where
        // nothing else asks for one. Taken, so it applies exactly once.
        // B12a: attach every window this frame is going to show, **before**
        // the reorder below. The reorder removes and re-adds every child in
        // `order`, and a `RemoveChild` naming a child that is not attached is
        // answered by Scenic closing the whole session (D5 SS9.1) -- so the
        // invariant the reorder needs is that everything in `order` already has
        // an edge, and this is where it is established.
        //
        // The attach set is deliberately **narrower** than `on_screen_ids`: it
        // is `placements` plus the park-deferring transitions, which is exactly
        // `order`. A window that is on screen only because it `defers_teardown`
        // -- a *minimized* window being closed, which fades where nobody can see
        // it -- is in neither set and keeps whatever attachment it had. See
        // b12a_parked_window_detach.md SS8.3.
        let detach_parked = self.config.layout.detach_parked;
        let viewports_parent = self.viewports_transform_id;
        let attach_set: std::collections::HashSet<TileId> = placements
            .iter()
            .map(|p| p.id.clone())
            .chain(
                self.motion
                    .transitions
                    .iter()
                    .filter(|(_, t)| t.kind.defers_park())
                    .map(|(id, _)| id.clone()),
            )
            .collect();
        // A window that has not entered the layout yet -- its view has not
        // resolved, or it has no size -- must keep its edge, or its viewport
        // never links and it never will (render/parking.rs). A closing window
        // has left the model too, and B12a deliberately keeps whatever
        // attachment it had, so it is excluded.
        let awaiting_layout: std::collections::HashSet<TileId> = self
            .visuals
            .frames
            .keys()
            .filter(|id| !self.model.contains(id) && !self.is_closing(id))
            .cloned()
            .collect();
        let parking_plan = crate::render::parking::attachment_plan(
            self.visuals.frames.iter().map(|(id, f)| (id.clone(), f.is_attached())),
            &attach_set,
            &self.on_screen_ids(&placements),
            &awaiting_layout,
            detach_parked,
        );
        for id in &parking_plan.attach {
            if let Some(frame) = self.visuals.frames.get_mut(id) {
                let _ = frame.attach(&self.flatland, &viewports_parent);
            }
        }

        // U5 fix 2: the curtain's fill is attached (sized to the display)
        // while the curtain is up and detached when it comes down. Attached
        // here, before the reorder, which removes and re-adds every child it
        // lists and must only name attached ones (D5 SS9.1).
        let curtain = self.curtain().covers_session();
        if curtain {
            let _ = self.backdrop.curtain_fill.set(
                &self.flatland,
                crate::curtain::FILL,
                display.w,
                display.h,
            );
            if !self.backdrop.curtain_fill_attached {
                self.flatland
                    .add_child(&viewports_parent, &self.backdrop.curtain_fill.transform_id)?;
                self.backdrop.curtain_fill_attached = true;
            }
        } else if self.backdrop.curtain_fill_attached {
            self.flatland
                .remove_child(&viewports_parent, &self.backdrop.curtain_fill.transform_id)?;
            self.backdrop.curtain_fill_attached = false;
        }
        if !curtain {
            self.inspect.record_curtain(false, self.backdrop.curtain_fill_attached, false);
        }

        let swap_raise = self.motion.swap_raise.take();
        // E1: a shell surface is attached to the same parent as the window
        // frames, so its band placement is a child-order question and the
        // reorder is what answers it.
        let needs_reorder = curtain
            || swap_raise.is_some()
            || !self.shell.surfaces.is_empty()
            || placements
                .iter()
                .any(|p| p.mode == WindowMode::Floating || p.layer != crate::layout::Layer::App);
        // The windows' bottom-to-top order on screen. Derived on every pass,
        // reorder or not, because the pointer hit list reads it (`restack`).
        //
        // D2: a minimizing window has left `placements`, but it is still on
        // screen for its animation -- so it must be re-attached with
        // everyone else, at the slot it last held. Without this it is the
        // only child not removed and re-added, which silently drops it to
        // the **bottom** of the z-order the instant minimize is pressed:
        // the window appears to dive behind its neighbours and only then
        // start shrinking.
        let mut order: Vec<TileId> = placements.iter().map(|p| p.id.clone()).collect();
        // D2c: while a tiling-toggle animation runs, the scene keeps the
        // order the user was looking at. Both directions of the toggle
        // re-derive the whole stacking order, and applying that on the
        // animation's first frame made occluded windows jump forward before
        // they had moved anywhere. A no-op when nothing is pinned.
        crate::layout::stacking::apply_z_pin(&mut order, &self.motion.z_pin);
        let mut deferred: Vec<(usize, TileId)> = self
            .motion
            .transitions
            .iter()
            .filter(|(_, t)| t.kind.defers_park())
            // **Only windows the layout is not already listing.** D5 made
            // this reachable: switching away and straight back gives a
            // window a live `WorkspaceLeave` *and* a place in `placements`,
            // and splicing it in anyway would put its id in `order` twice
            // -- so the second `remove_child` names a child that is no
            // longer attached, which Flatland treats as a protocol error
            // and answers by closing the session. `order` must contain each
            // window at most once.
            .filter(|(id, _)| !placements.iter().any(|p| &p.id == *id))
            .filter_map(|(id, _)| self.motion.laid_out_z.get(id).map(|z| (*z, id.clone())))
            .collect();
        // Ascending, so each insert lands before the next one's slot is
        // shifted by it.
        deferred.sort_by_key(|(z, _)| *z);
        for (z, id) in deferred {
            let at = z.min(order.len());
            order.insert(at, id);
        }
        // D2e: applied **after** the park splice, so a park-deferred
        // window's slot is already accounted for. A *relative* raise, not a
        // move to the end: appending would put an App window above a
        // floating one, and above a Top/Overlay shell surface once Epic E
        // lands, which is exactly what A7's bands exist to prevent.
        if let Some((raised, over)) = &swap_raise {
            crate::layout::stacking::raise_over(&mut order, raised, over);
        }
        self.motion.window_stack = order;
        self.restack(needs_reorder)?;

        // A1's interactive-resize proxy: while a resize grab is live the client
        // keeps its start-size buffer and the window manager stretches it, so a
        // drag costs no client repaints and no sysmem churn.
        //
        // B11 makes the alternative affordable. With `[layout] live_resize`, the
        // client is handed its real size on every layout pass and repaints
        // crisply -- which is only sane because a resize inside the buffer
        // envelope now costs six Flatland calls and no allocation. Leaving the
        // ids `None` is the whole of the switch: every consumer below already
        // treats "not being resized" as "use the current rect at scale 1".
        let mut resized_tile_id = None;
        let mut resized_start_rect = None;
        if !self.config.layout.live_resize {
            if let Grab::Resize { id, start_rect, .. } = &self.pointer.grab {
                resized_tile_id = Some(id);
                resized_start_rect = Some(start_rect);
            }
        }

        for p in &placements {
            let view = match self.tiles.get(&p.id) {
                Some(v) => v,
                None => continue,
            };

            // D3b: while a geometry transition is live the window is not at
            // its committed rect; the body must be laid out at the interpolated
            // one, or a layout landing mid-maximize snaps the content while the
            // animation is still running.
            let animating_rect = self.rescaling_rect(&p.id);
            let viewport_current = match animating_rect {
                Some(r) => {
                    self.viewport_rect_for_rect(r, p.mode, self.effective_decorations_of(&p.id))
                }
                None => self.viewport_rect_for(p),
            };
            // D2d: a window in the middle of *shrinking* keeps its old, larger
            // buffer, and the window manager downscales it -- rather than the
            // client repainting small and that small buffer being magnified for
            // the length of the animation. Same mechanism as the resize proxy
            // below, different trigger, and the composed display size is
            // identical either way: only which pixels fill it changes.
            let shrink_pin = self.shrink_pin_rect(&p.id).map(|before| {
                self.viewport_rect_for_rect(before, p.mode, self.effective_decorations_of(&p.id))
            });
            let (viewport_logical, scale) = if let Some(pinned) = shrink_pin {
                let scale_x = viewport_current.w as f32 / pinned.w.max(1) as f32;
                let scale_y = viewport_current.h as f32 / pinned.h.max(1) as f32;
                (pinned, fidl_fuchsia_math::VecF { x: scale_x, y: scale_y })
            } else if let Some(resized_id) = resized_tile_id {
                if resized_id == &p.id {
                    let viewport_start = self.viewport_rect_for_rect(
                        *resized_start_rect.unwrap(),
                        WindowMode::Floating,
                        self.effective_decorations_of(&p.id),
                    );
                    let scale_x = viewport_current.w as f32 / viewport_start.w.max(1) as f32;
                    let scale_y = viewport_current.h as f32 / viewport_start.h.max(1) as f32;
                    (viewport_start, fidl_fuchsia_math::VecF { x: scale_x, y: scale_y })
                } else {
                    (viewport_current, fidl_fuchsia_math::VecF { x: 1.0, y: 1.0 })
                }
            } else if animating_rect.is_some() {
                // D3b: growing. The client is already at its committed size, so
                // that is the pin, and the compensating scale is the
                // interpolated size over it -- reaching 1.0 exactly at rest.
                let committed = self.viewport_rect_for(p);
                let scale_x = viewport_current.w as f32 / committed.w.max(1) as f32;
                let scale_y = viewport_current.h as f32 / committed.h.max(1) as f32;
                (committed, fidl_fuchsia_math::VecF { x: scale_x, y: scale_y })
            } else {
                (viewport_current, fidl_fuchsia_math::VecF { x: 1.0, y: 1.0 })
            };

            // G1: a client that does not scale itself can be scaled *for* it
            // -- a `device / scale` viewport plus a matching Flatland scale
            // (`content_mode = "flatland"`). It composes with the pin above by
            // multiplication, because both are ratios of the same rect.
            let content = self.content_scale(&p.id).unwrap_or(1.0);
            let props = ui_comp::ViewportProperties {
                logical_size: Some(fidl_fuchsia_math::SizeU {
                    width: crate::render::scale::content_logical_size(
                        viewport_logical.w.max(1),
                        content,
                    ),
                    height: crate::render::scale::content_logical_size(
                        viewport_logical.h.max(1),
                        content,
                    ),
                }),
                ..Default::default()
            };
            let scale = fidl_fuchsia_math::VecF { x: scale.x * content, y: scale.y * content };
            // C5a: the window's position goes on its frame, once; the body
            // sits at a constant local offset that depends only on the mode.
            // So a pure move issues exactly one Flatland call for the whole
            // window, and this `set_translation` is a no-op after the first
            // layout unless the mode changes.
            let (local_x, local_y) =
                self.chrome.viewport_local_offset(p.mode, self.effective_decorations_of(&p.id));
            let translation = fidl_fuchsia_math::Vec_ { x: local_x, y: local_y };
            self.flatland.set_viewport_properties(&view.viewport_content_id, &props)?;
            self.flatland.set_translation(&view.viewport_transform_id, &translation)?;
            self.flatland.set_scale(&view.viewport_transform_id, &scale)?;
            if let Some(frame) = self.visuals.frames.get_mut(&p.id) {
                frame.set_position(&self.flatland, p.rect.x, p.rect.y)?;
            }
            // D2: remember where this window was put -- both its rect and its
            // slot in the bottom-to-top order. A minimizing window is gone from
            // `placements` by the time its animation runs, so this is the only
            // record of the size anchored scale needs and the z it must keep.
            self.motion.laid_out_rects.insert(p.id.clone(), p.rect);
            if let Some(z) = placements.iter().position(|q| q.id == p.id) {
                self.motion.laid_out_z.insert(p.id.clone(), z);
            }
        }

        // Park every window that is not on-screen this frame: minimized ones
        // (A6, absent from `placements`) and every window belonging to an
        // inactive workspace (A9). Since C5a that is **one** off-screen
        // translation on the frame, which takes the body, title, shadow and
        // ring with it. Nothing is released, so the app keeps running and
        // reappears instantly on switch/restore.
        let visible: std::collections::HashSet<&TileId> =
            placements.iter().map(|p| &p.id).collect();
        for (id, frame) in self.visuals.frames.iter_mut() {
            if visible.contains(id) {
                continue;
            }
            // D2: a minimizing window has left `placements` -- that is what
            // minimizing means -- but parking it now would teleport it
            // off-screen before anyone saw the animation. It parks itself when
            // the transition completes.
            if self.motion.transitions.get(id).is_some_and(|t| t.kind.defers_park()) {
                continue;
            }
            let _ = frame.park(&self.flatland);
        }
        // B12a: and cut the edges. Detachment is the only thing Flatland offers
        // that removes a window's subtree from the global topology, which is
        // what flips its client's `ParentViewportStatus` to
        // `DISCONNECTED_FROM_DISPLAY` and lets it stop rendering and release its
        // buffers (B12b). Safe to run after the z-order reorder above because
        // the reorder only touches the *attach* set, which is a subset of the
        // on-screen set -- so it can never have re-added a frame this loop is
        // about to cut. `detach_window` is shared with `complete_transition`,
        // which is where a park-deferring window is cut instead.
        for id in parking_plan.detach.clone() {
            self.detach_window(&id);
        }
        // B33: the snap preview (a no-op unless it changed).
        self.visuals.chrome_layer.apply(&self.flatland)?;
        self.metrics.on_chrome_redraw();

        // Hit regions. Two modes, chosen by whether the G4 interposer is live:
        //
        // - **Interposer (primary).** One infinite hit region makes the WM the
        //   top hit everywhere, so Scenic hands it the whole mouse stream;
        //   samples over a client body are then re-injected. This is what makes
        //   hover-accurate cursor shapes and universal click-to-raise possible,
        //   and it is published once rather than per layout.
        // - **Fallback.** Without the injector capability the WM must not
        //   swallow input it cannot forward, so it keeps the pre-G4 per-chrome
        //   finite regions and clients keep receiving their own events.
        if self.pointer.interposer.is_available() {
            if !self.pointer.infinite_hit_region {
                self.flatland.set_infinite_hit_region(
                    &self.visuals.chrome_layer.transform_id,
                    ui_comp::HitTestInteraction::Default,
                )?;
                self.pointer.infinite_hit_region = true;
                log::info!("G4: WM published an infinite hit region (interposer active)");
            }
        } else {
            let mut hit_regions = Vec::new();
            for p in &placements {
                let d = self.effective_decorations_of(&p.id);
                let rects = match p.mode {
                    WindowMode::Tiled => {
                        vec![hover::move_band_rect(p.rect, self.chrome.metrics(), d)]
                    }
                    WindowMode::Floating => self.floating_hit_rects(p.rect, d),
                };
                for r in rects {
                    hit_regions.push(ui_comp::HitRegion {
                        region: fidl_fuchsia_math::RectF {
                            x: r.x as f32,
                            y: r.y as f32,
                            width: r.w as f32,
                            height: r.h as f32,
                        },
                        hit_test: ui_comp::HitTestInteraction::Default,
                    });
                }
            }
            self.flatland.set_hit_regions(&self.visuals.chrome_layer.transform_id, &hit_regions)?;
        }

        // E1: place the anchored surfaces. A no-op for any whose rect did not
        // change, so this costs nothing on an ordinary frame.
        self.layout_shell_surfaces()?;

        // A8 phase 3: and the popups, after the surfaces they anchor to have
        // been placed -- a popup's `anchor_rect` is parent-relative, so its
        // parent's resolved origin has to be current before it is composed.
        // Also a no-op when nothing moved.
        self.layout_popups()?;

        // E3: the dock's auto-hide reads the model here -- the placements
        // this pass just made, the popups, the fullscreen focus -- so no
        // verb has to remember to tell it (D4's `sync_focus_levels` shape).
        {
            let rects: Vec<Rect> = placements.iter().map(|p| p.rect).collect();
            self.observe_autohide_layout(&rects);
        }

        // G4.2: drop injector devices for windows that are no longer live, so a
        // closed or parked window never leaves a registered device behind.
        // E1: live shell surfaces count as live -- they are injection targets
        // too, and omitting them would tear their device down every pass.
        //
        // **B12a made "live" mean something narrower, and the comment above was
        // already written for the new meaning.** The set used to be every
        // window, because a parked window was merely translated off-screen and
        // was still perfectly injectable; now it has left the scene graph, and
        // `Inject()` naming a target outside the injector's context hierarchy is
        // a protocol error that Scenic answers by **closing the device
        // channel** ("making an invalid hierarchy", epitaph -20 -- observed on
        // FEMU the first time this ran). The window that hit it was the one the
        // pointer happened to be resting on when it was parked: the next sample
        // routed elsewhere, which emits a farewell `Remove` into the window that
        // just left, which is exactly the illegal call.
        //
        // So the injectable set is now stated as what it has always meant:
        // **the windows actually in the scene graph**. Unregistering here is
        // what makes `apply`'s existing "no device, no goodbye" guard fire for
        // that `Remove` instead.
        let mut live: std::collections::HashSet<TileId> = self
            .visuals
            .frames
            .iter()
            .filter(|(_, frame)| frame.is_attached())
            .map(|(id, _)| id.clone())
            .collect();
        live.extend(self.live_shell_ids());
        live.extend(self.live_popup_ids());
        // Kept as a **reconciler** even though `detach_window` now unregisters
        // each window as it parks: this is the sweep that catches a window that
        // left by some path neither of them knows about.
        for id in self.pointer.interposer.retain_live(&live) {
            let _ = self.pointer.router.forget(&id);
        }

        self.sync_focus_levels(&placements);
        self.reconcile_chrome_tiles(&placements)?;
        self.reconcile_shadows(&placements)?;
        self.reconcile_rings(&placements)?;

        // B7: record the layout-pass cost and refresh the window-model snapshot
        // gauges (design §3.1). Counts are drawn from the active workspace.
        let layout_dur = zx::MonotonicInstant::get().into_nanos() - layout_start;
        self.metrics.on_layout(layout_dur, placements.len() as u64);
        let floating = placements.iter().filter(|p| p.mode == WindowMode::Floating).count() as u64;
        let tiled = placements.iter().filter(|p| p.mode == WindowMode::Tiled).count() as u64;
        self.metrics.set_window_snapshot(
            self.tiles.len() as u64,
            floating,
            tiled,
            self.focus.minimize_stack.len() as u64,
            self.visuals.chrome_tiles.len() as u64,
            self.model.count() as u64,
            self.model.active_index() as u64,
        );

        // B6: size the shaped-title cache to the working set, and mirror both
        // cache levels into the metrics. This is the one place that knows the
        // window count *after* the chrome pass has run, so the counters it
        // publishes already include this frame's shaping.
        self.visuals.chrome_fonts.set_window_count(self.tiles.len());
        self.metrics.set_text_cache_stats(self.visuals.chrome_fonts.cache_stats());

        self.sync_window_inspect(&placements);
        Ok(())
    }

    /// T2: mirror every window's state, focus, workspace and rect into
    /// `root/windows/by_id` (see `window_inspect.rs`). Ids are E0's, so they
    /// match `wm-ctl windows`.
    fn sync_window_inspect(&mut self, placements: &[crate::layout::Placement]) {
        let mut rows = Vec::with_capacity(self.tiles.len());
        let (tiles, attention, list) =
            (&self.tiles, &self.focus.attention, &self.inspect.window_list);
        let ids = &mut self.lifecycle.window_ids;
        let model = &self.model;
        crate::snapshot::visit_windows(model, |tile, workspace, state, focused| {
            let id = ids.id_for(tile);
            let transient_for = model.transient_parent(tile).map(|p| ids.id_for(&p));
            let rect = placements.iter().find(|p| &p.id == tile).map(|p| p.rect);
            // Only a window the mirror has not seen needs its app id, so a
            // pass with no new windows copies no strings.
            let app_id = (!list.contains(id)).then(|| {
                crate::wm::window_meta(tiles, attention, tile)
                    .app_id
                    .map(str::to_string)
                    .unwrap_or_default()
            });
            rows.push((
                id,
                crate::window_inspect::WindowFacts {
                    state,
                    focused,
                    workspace,
                    rect,
                    transient_for,
                },
                app_id,
            ));
        });
        self.inspect.window_list.sync(rows);
    }

    /// Every window that is **on screen right now**: the ones the layout
    /// placed, plus the ones it has stopped listing that are still visible for
    /// an animation (a minimizing window, one sliding off on a workspace
    /// switch, one fading out on close).
    ///
    /// One predicate, because there are now four things that have to agree
    /// about it — the park sweep, the z-order splice, the ring and the shadow —
    /// and every time one of them was missed the window lost a piece of itself
    /// mid-flight.
    pub(crate) fn on_screen_ids(
        &self,
        placements: &[Placement],
    ) -> std::collections::HashSet<TileId> {
        let mut out: std::collections::HashSet<TileId> =
            placements.iter().map(|p| p.id.clone()).collect();
        out.extend(
            self.motion
                .transitions
                .iter()
                .filter(|(_, t)| t.kind.defers_park() || t.kind.defers_teardown())
                .map(|(id, _)| id.clone()),
        );
        out
    }

    /// D3b: the animating rect of every placement currently in a geometry
    /// transition, gathered once so the reconcilers can look it up without
    /// borrowing `self` inside their loops.
    pub(crate) fn animating_rects(
        &self,
        placements: &[Placement],
    ) -> std::collections::HashMap<TileId, Rect> {
        placements
            .iter()
            .filter_map(|p| self.rescaling_rect(&p.id).map(|r| (p.id.clone(), r)))
            .collect()
    }

    /// D3b: apply one window's **geometry-dependent** surfaces at `rect` — the
    /// header's slice layout, the ring's and shadow's nine-patch, and the body
    /// viewport's pin and scale.
    ///
    /// Called from two places on purpose, and they must not derive different
    /// answers: `layout_tiles` calls it with the committed rect, and D3b's
    /// animation tick with the interpolated one. Everything here is
    /// no-op-guarded property work — no raster, because D3a made a header's
    /// width free to change and C3/C5 are nine-sliced.
    ///
    /// Focus, gating and visibility are deliberately **not** here: they are not
    /// geometry, they have their own owners (D4's focus levels, C5's and C3's
    /// state gating), and mixing them in would give the animation tick a say in
    /// questions it has no business answering.
    pub(crate) fn apply_window_geometry(&mut self, id: &TileId, rect: Rect) -> Result<(), Error> {
        let metrics = self.chrome.metrics();
        let radius = self.visuals.corner_mask.radius();
        let d = self.effective_decorations_of(id);
        let mode =
            if self.model.is_floating(id) { WindowMode::Floating } else { WindowMode::Tiled };
        let state = self.model.state_of(id);

        if let Some(tile) = self.visuals.chrome_tiles.get_mut(id) {
            let _ = tile.set_geometry(&self.flatland, rect.w, metrics, radius);
        }
        // C8: the chips follow the header's buttons through the animation.
        self.place_chips(id, rect.w, rect.h, d.wm_owns_chrome());
        if let Some(ring) = self.visuals.rings.get_mut(id) {
            let style = self.visuals.ring_style;
            if !style.is_empty() && crate::render::ring::shows_ring(state, mode) {
                let rounding = crate::render::corners::ring_rounding_for(state, mode, d);
                let _ = ring.set_rect(&self.flatland, rect, style, rounding);
            }
        }
        if let Some(shadow) = self.visuals.shadows.get_mut(id) {
            let geom = self.visuals.shadow_geometry;
            let offset_y = self.chrome.shadow_offset_y;
            if !geom.is_empty() && crate::render::shadow::casts_shadow(state, mode) {
                let _ = shadow.set_rect(&self.flatland, rect, geom, offset_y);
            }
        }

        // The body. D2d's rule is unchanged -- a shrinking window keeps its old,
        // larger buffer -- and only what the compensating scale is measured
        // against changes: it is now the *interpolated* size over the pinned
        // one, because the frame no longer contributes a scale of its own.
        let Some(view) = self.tiles.get(id) else { return Ok(()) };
        let displayed = self.chrome.viewport_rect_for(rect, mode, d);
        let pinned = match self.shrink_pin_rect(id) {
            Some(before) => self.chrome.viewport_rect_for(before, mode, d),
            None => self
                .motion
                .laid_out_rects
                .get(id)
                .map(|committed| self.chrome.viewport_rect_for(*committed, mode, d))
                .unwrap_or(displayed),
        };
        // G1: the same content scale the layout pass applies (see above), so a
        // transition cannot momentarily un-scale a Flatland-scaled client.
        let content = self.content_scale(id).unwrap_or(1.0);
        let props = ui_comp::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU {
                width: crate::render::scale::content_logical_size(pinned.w.max(1), content),
                height: crate::render::scale::content_logical_size(pinned.h.max(1), content),
            }),
            ..Default::default()
        };
        let scale = fidl_fuchsia_math::VecF {
            x: displayed.w as f32 / pinned.w.max(1) as f32 * content,
            y: displayed.h as f32 / pinned.h.max(1) as f32 * content,
        };
        self.flatland.set_viewport_properties(&view.viewport_content_id, &props)?;
        self.flatland.set_scale(&view.viewport_transform_id, &scale)?;
        Ok(())
    }

    /// B3/B5/D3a: drive each window's title-bar
    /// [`crate::chrome_tile::ChromeTile`] from the arrangement.
    ///
    /// Two separate questions per window, and D3a is the split between them:
    ///
    /// - **Where do the header's pieces go?** Answered every pass by
    ///   `set_geometry`, in no-op-guarded Flatland transform ops. A move or a
    ///   resize is *only* this, and writes no pixels.
    /// - **What is in them?** Answered by a [`PieceMask`] — which parts of the
    ///   header changed — rather than by the old boolean "does this tile need a
    ///   raster?". A focus change recolours the control glyphs and the title
    ///   and leaves the background pieces alone; a retitle touches one piece; a
    ///   resize touches none.
    ///
    /// The pure `render::chrome_diff` classifier still finds the windows whose
    /// chrome changed; the companion checks below (title, focus, caps) say
    /// *how*, in the shape C1 established for retitling.
    pub(crate) fn reconcile_chrome_tiles(&mut self, placements: &[Placement]) -> Result<(), Error> {
        use crate::render::chrome_diff::{WindowDelta, diff};
        use crate::render::header::{self, HeaderPiece, PieceMask};

        let palette = self.visuals.chrome_layer.palette;
        let metrics = self.chrome.metrics();
        let radius = self.visuals.corner_mask.radius();
        let style = crate::render::title_text::TitleStyle {
            font_px: self.config.theme.title_font_px,
            color: palette.title_text,
        };

        // Which pieces of which window's header need repainting. `Resized` is
        // deliberately absent: since D3a a size change is geometry, not paint.
        let mut dirty: std::collections::HashMap<TileId, PieceMask> =
            diff(&self.visuals.prev_placements, placements)
                .into_iter()
                .filter_map(|d| match d {
                    // A new window has nothing in any piece yet; a mode toggle changes
                    // the corner rounding, which lives in both caps.
                    WindowDelta::Appeared(id) => Some((id, PieceMask::ALL)),
                    WindowDelta::Restyled(id) => Some((id, PieceMask::CAPS)),
                    _ => None,
                })
                .collect();
        let mark = |dirty: &mut std::collections::HashMap<TileId, PieceMask>,
                    id: &TileId,
                    mask: PieceMask| {
            dirty.entry(id.clone()).or_insert(PieceMask::NONE).insert(mask);
        };

        // C1: a retitled window has identical geometry, so the placement diff
        // is silent about it. Compare against what each tile last drew and mark
        // exactly that one piece.
        let titles: std::collections::HashMap<TileId, String> =
            placements.iter().map(|p| (p.id.clone(), self.title_for(&p.id))).collect();
        for id in crate::render::chrome_diff::retitled(&self.visuals.rendered_titles, &titles) {
            mark(&mut dirty, &id, PieceMask::of(HeaderPiece::Title));
        }

        // Focus changes the titlebar's *pixels*, not just its opacity: since the
        // libcosmic restyle, the title text and all three control glyphs are
        // accent-coloured when focused and grey when not. The placement diff
        // reports focus as `OpacityOnly` (correctly — the geometry is
        // identical), so this is the companion check, the same shape C1 uses
        // for retitling. The header *background* is focus-invariant, which is
        // why this is `FOCUS` and not `ALL`.
        let focus: std::collections::HashMap<TileId, bool> =
            placements.iter().map(|p| (p.id.clone(), p.focused)).collect();
        let refocused: Vec<TileId> = focus
            .iter()
            .filter_map(|(id, now)| match self.visuals.rendered_focus.get(id) {
                Some(before) if before == now => None,
                // Absent means "never drawn"; `Appeared` already covers that.
                None => None,
                _ => Some(id.clone()),
            })
            .collect();
        for id in refocused {
            mark(&mut dirty, &id, PieceMask::FOCUS);
        }

        // C2: the corner rounding and the maximize glyph both come from the A6
        // window state. Before D3a they rode the geometry change every state
        // transition also causes; now that a geometry change rasters nothing,
        // they need a companion check of their own — the third instance of the
        // C1 pattern.
        let caps: std::collections::HashMap<
            TileId,
            (crate::render::corners::CornerRounding, bool),
        > = placements
            .iter()
            .map(|p| {
                let state = self.model.state_of(&p.id);
                (
                    p.id.clone(),
                    (
                        crate::render::corners::rounding_for(state, p.mode),
                        state.is_managed() && !state.is_minimized(),
                    ),
                )
            })
            .collect();
        let restated: Vec<TileId> = caps
            .iter()
            .filter_map(|(id, now)| match self.visuals.rendered_caps.get(id) {
                Some(before) if before == now => None,
                None => None,
                _ => Some(id.clone()),
            })
            .collect();
        for id in restated {
            mark(&mut dirty, &id, PieceMask::CAPS);
        }

        let animating = self.animating_rects(placements);

        // Whether the WM owns any chrome on each window. False only for a
        // fullscreen one, whose title tile is hidden rather than released.
        // Gathered here rather than inside the loop below, which holds a
        // mutable borrow of `chrome_tiles`.
        let chrome_owned: std::collections::HashMap<TileId, bool> = placements
            .iter()
            .map(|p| (p.id.clone(), self.effective_decorations_of(&p.id).wm_owns_chrome()))
            .collect();

        // A4: a config reload changed the theme. That is invisible to all of
        // the checks above — the geometry is identical and so is the text — so
        // it is signalled out of band and re-rasters everything, once.
        if std::mem::take(&mut self.visuals.chrome_restyle_pending) {
            for p in placements {
                mark(&mut dirty, &p.id, PieceMask::ALL);
            }
        }

        // D3a: the title is re-shaped only when a new fitting would actually
        // differ — it stopped fitting, or it is ellipsized and the room changed
        // by a quantum. A title that fits is repositioned, never re-shaped, so
        // a resize drag costs it nothing at all. (The first FEMU measurement
        // re-fitted on every quantum crossing regardless, which was the entire
        // remaining cost of a drag; see the design doc §12.)
        let refits: Vec<TileId> = placements
            .iter()
            .filter(|p| {
                self.visuals.chrome_tiles.get(&p.id).is_some_and(|tile| {
                    // D3b: the width the header is actually *placed* at, which
                    // during a geometry transition is the interpolated one.
                    // Fitting for the committed width while placing at the
                    // animating one lets the two disagree about whether the
                    // title still fits.
                    let w = animating.get(&p.id).map(|r| r.w).unwrap_or(p.rect.w);
                    let avail = header::title_avail(tile.atlas(), w, metrics, radius);
                    tile.needs_refit(avail)
                })
            })
            .map(|p| p.id.clone())
            .collect();
        for id in refits {
            mark(&mut dirty, &id, PieceMask::of(HeaderPiece::Title));
        }

        // Z-order for the title tiles is handled in `layout_tiles` (they are
        // interleaved with the viewports), so here we only apply per-tile
        // position / opacity / raster / geometry.
        for p in placements {
            let Some(tile) = self.visuals.chrome_tiles.get_mut(&p.id) else { continue };
            // C5a: the title strip sits at its frame's origin, so this is
            // a constant and the call is a no-op after the first layout —
            // the window's movement is carried by the frame alone.
            let _ = tile.set_position(&self.flatland, 0, 0);
            // Focus used to be expressed here as B5's opacity dim. It is
            // now expressed as a **recolour** (libcosmic's rule: accent
            // contents when focused, grey when not), so the dim is both
            // redundant and harmful — a dark header at 0.82 over an empty
            // desktop composites *lighter* than the focused one, which
            // reads backwards. The tile stays fully opaque; colour carries
            // focus.
            //
            // The one thing that *does* hide it is fullscreen, where the WM
            // owns no chrome at all. Hidden rather than released: a fullscreen
            // window is still a declared-SSD window and will want its tile back
            // on the way out, which a release would make an async problem
            // (C6 §9).
            let visible = chrome_owned.get(&p.id).copied().unwrap_or(true);
            let _ = tile.set_opacity(&self.flatland, if visible { 1.0 } else { 0.0 });

            let which = dirty.get(&p.id).copied().unwrap_or(PieceMask::NONE);
            if !which.is_empty() {
                let title = titles.get(&p.id).map(String::as_str).unwrap_or("");
                let (rounding, maximized) = caps.get(&p.id).copied().unwrap_or_default();
                let draw = crate::chrome_tile::TileDraw {
                    palette: &palette,
                    cell_w: p.rect.w,
                    metrics,
                    corner_mask: &self.visuals.corner_mask,
                    rounding,
                    maximized,
                    focused: p.focused,
                    title,
                    style,
                };
                let titles = u64::from(which.contains(HeaderPiece::Title));
                let caps = which.iter().count() as u64 - titles;
                match tile.raster(&self.flatland, &draw, &mut self.visuals.chrome_fonts, which) {
                    Ok(bytes) => self.metrics.on_header_raster(titles, caps, bytes),
                    Err(e) => log::warn!("D3a: rastering {}'s header: {e}", p.id),
                }
                self.visuals.rendered_titles.insert(p.id.clone(), title.to_string());
                self.visuals.rendered_focus.insert(p.id.clone(), p.focused);
                self.visuals.rendered_caps.insert(p.id.clone(), (rounding, maximized));
            }
            // Always last, and always: the geometry depends on the title's ink
            // width, which a raster may just have changed. D3b: at the
            // *animating* width while a geometry transition is live, so a
            // layout landing mid-maximize does not snap the header to its
            // final width.
            let w = animating.get(&p.id).map(|r| r.w).unwrap_or(p.rect.w);
            let _ = tile.set_geometry(&self.flatland, w, metrics, radius);
        }

        // C8: the hover chips sit on the control row the header was just
        // placed at, and are visible exactly when the header is -- the same
        // `chrome_owned` flag, so a fullscreen window can never light one.
        for p in placements {
            let w = animating.get(&p.id).map(|r| r.w).unwrap_or(p.rect.w);
            let visible = chrome_owned.get(&p.id).copied().unwrap_or(true);
            self.place_chips(&p.id, w, p.rect.h, visible);
        }

        // C5a: parking a window is one translation on its frame
        // (`layout_tiles`), which takes the title strip with it — so there is
        // no per-tile parking loop here any more.

        self.visuals.prev_placements = placements.to_vec();
        Ok(())
    }

    /// C3: drive each floating window's drop shadow from the arrangement.
    ///
    /// Everything here is a transform or property op — the texture is blurred
    /// once at bring-up and shared, so no path through this function
    /// rasterizes anything. Three cheap calls in the common cases:
    ///
    /// - **move** -> one `SetTranslation` on the shadow root (the slice
    ///   destinations are local and depend only on the size);
    /// - **focus** -> one `SetOpacity`, perceptual->linear per C0 decision 4;
    /// - **state change / park** -> `SetOpacity(0)`, no resource churn.
    ///
    /// A resize re-applies the eight slices, which is at most sixteen
    /// no-op-guarded calls, all coalesced under B4's single present.
    pub(crate) fn reconcile_shadows(&mut self, placements: &[Placement]) -> Result<(), Error> {
        if self.visuals.shadows.is_empty() {
            return Ok(());
        }
        let geom = self.visuals.shadow_geometry;
        let offset_y = self.chrome.shadow_offset_y;
        let focused_op = self.config.theme.shadow_opacity_focused;
        let unfocused_op = self.config.theme.shadow_opacity_unfocused;
        // A4: a theme reload changed the blur geometry, which no placement diff
        // can see (the geometry is identical). Force one full re-apply.
        let refresh = std::mem::take(&mut self.visuals.shadow_refresh_pending);
        let animating = self.animating_rects(placements);

        for p in placements {
            let Some(shadow) = self.visuals.shadows.get_mut(&p.id) else { continue };
            let state = self.model.state_of(&p.id);
            if !crate::render::shadow::casts_shadow(state, p.mode) || geom.is_empty() {
                let _ = shadow.set_opacity(&self.flatland, 0.0);
                continue;
            }
            // D3b: the animating rect, for the same reason the ring uses it.
            let rect = animating.get(&p.id).copied().unwrap_or(p.rect);
            if refresh {
                let _ = shadow.refresh(&self.flatland, rect, geom, offset_y);
            } else {
                let _ = shadow.set_rect(&self.flatland, rect, geom, offset_y);
            }

            // D4: same rule as the ring — the shadow strength follows the
            // focus level, so a relayout mid-fade does not snap it.
            let level = self
                .focus
                .focus_levels
                .get(&p.id)
                .copied()
                .unwrap_or_else(|| crate::render::focus::target_level(p.focused));
            let v = crate::render::focus::visuals(
                level,
                crate::render::focus::ShadowLevels {
                    perceptual_focused: focused_op,
                    perceptual_unfocused: unfocused_op,
                },
            );
            let _ = shadow.set_opacity(&self.flatland, v.shadow_linear);
        }

        // Windows absent from the arrangement (minimized / parked on another
        // workspace) must not leave a shadow behind on an empty patch of
        // desktop. One call, resources kept, exactly like the parked tiles --
        // but not while the window is still on screen animating, for the reason
        // `reconcile_rings` states at the same point.
        let on_screen = self.on_screen_ids(placements);
        for (id, shadow) in self.visuals.shadows.iter_mut() {
            if !on_screen.contains(id) {
                let _ = shadow.set_opacity(&self.flatland, 0.0);
            }
        }

        // B7: the object-count sentinel the C3 design asks for. Nine
        // transforms and eight images ride on each of these, so it must track
        // the floating window count and never drift above it.
        self.metrics.shadows_active = placements
            .iter()
            .filter(|p| {
                self.visuals.shadows.contains_key(&p.id)
                    && !geom.is_empty()
                    && crate::render::shadow::casts_shadow(self.model.state_of(&p.id), p.mode)
            })
            .count() as u64;
        Ok(())
    }

    /// C5: drive each window's accent ring from the arrangement.
    ///
    /// Everything here is a transform or property op — the four-band texture is
    /// drawn once at bring-up and shared, so no path through this function
    /// rasterizes. The costs, in the order they matter:
    ///
    /// - **focus** -> **two** `SetOpacity` calls, one per co-located slice set.
    ///   This is the whole reason the ring is two sets rather than one
    ///   recoloured set, and it is the seam D4 tweens into a crossfade;
    /// - **move** -> one `SetTranslation` on the ring root (slice destinations
    ///   are local and depend only on the size);
    /// - **state change / park** -> one `SetOpacity` on the root, which nests
    ///   with the per-set focus opacity rather than fighting it.
    ///
    /// A resize (or a change to C2's per-corner rounding, which selects which
    /// band each corner slice samples) re-applies the sixteen slices.
    pub(crate) fn reconcile_rings(&mut self, placements: &[Placement]) -> Result<(), Error> {
        if self.visuals.rings.is_empty() {
            return Ok(());
        }
        let style = self.visuals.ring_style;
        // Read once: `shadow_levels()` borrows `self`, and the loop below holds
        // a mutable borrow of `self.rings`.
        let shadow_levels = self.shadow_levels();
        // A4: a theme reload changed the width or the colours, which no
        // placement diff can see. Force one full re-apply.
        let refresh = std::mem::take(&mut self.visuals.ring_refresh_pending);
        let animating = self.animating_rects(placements);
        // C18: read before the loop's mutable borrow of `self.rings`.
        let decorations: std::collections::HashMap<
            TileId,
            crate::render::decorations::DecorationMode,
        > = placements
            .iter()
            .map(|p| (p.id.clone(), self.effective_decorations_of(&p.id)))
            .collect();

        for p in placements {
            let Some(ring) = self.visuals.rings.get_mut(&p.id) else { continue };
            let state = self.model.state_of(&p.id);
            if !crate::render::ring::shows_ring(state, p.mode) || style.is_empty() {
                let _ = ring.set_visible(&self.flatland, false);
                continue;
            }
            // C2 owns the corner rule; the ring reads it rather than deriving
            // a second answer, which is what keeps a snapped window's ring and
            // its titlebar square on the same two corners.
            let rounding = crate::render::corners::ring_rounding_for(
                state,
                p.mode,
                decorations.get(&p.id).copied().unwrap_or_default(),
            );
            // D3b: a window mid-geometry-transition is not at its committed
            // rect, and a layout landing now must re-apply what the animation
            // would have rather than snapping it there (D4 §11.1's rule, in a
            // third property).
            let rect = animating.get(&p.id).copied().unwrap_or(p.rect);
            if refresh {
                let _ = ring.refresh(&self.flatland, rect, style, rounding);
            } else {
                let _ = ring.set_rect(&self.flatland, rect, style, rounding);
            }
            // D4: the *level*, not the bool. A layout landing mid-crossfade
            // re-applies exactly what the animation would have, so the two
            // writers cannot fight over the same property (D2 §8.1's rule,
            // applied to focus).
            let level = self
                .focus
                .focus_levels
                .get(&p.id)
                .copied()
                .unwrap_or_else(|| crate::render::focus::target_level(p.focused));
            let v = crate::render::focus::visuals(level, shadow_levels);
            let _ = ring.set_focus_opacity(&self.flatland, v.ring_focused, v.ring_muted);
            let _ = ring.set_visible(&self.flatland, true);
        }

        // Windows absent from the arrangement (minimized / parked on another
        // workspace) must not leave a ring behind on empty desktop -- **unless
        // they are still on screen playing an animation.**
        //
        // A minimizing window and a window sliding off on a workspace switch
        // have both left `placements` and are both still visible, and hiding
        // their ring mid-flight does not merely remove a decoration: C5 draws
        // the ring *inward*, filling the `floating_border` gutter a floating
        // window has always reserved, so taking it away exposes four pixels of
        // desktop down each side of the content while the header still spans
        // the whole cell. That is what "the header looks bigger than the
        // content" was.
        //
        // C6 §11's lesson for the second time — *gating a surface off is not
        // the same as removing what it was covering* — and D2 §10.1's for the
        // third: anything that keeps a window on screen after the layout has
        // stopped listing it has to answer for its ring and its shadow, not
        // just its position and its z.
        let on_screen = self.on_screen_ids(placements);
        for (id, ring) in self.visuals.rings.iter_mut() {
            if !on_screen.contains(id) {
                let _ = ring.set_visible(&self.flatland, false);
            }
        }

        // B7: the object-count sentinel (nineteen transforms and sixteen images
        // ride on each of these).
        self.metrics.rings_active = placements
            .iter()
            .filter(|p| {
                self.visuals.rings.contains_key(&p.id)
                    && !style.is_empty()
                    && crate::render::ring::shows_ring(self.model.state_of(&p.id), p.mode)
            })
            .count() as u64;
        Ok(())
    }

    /// C1: the title to draw for `id`. Falls back through the design's
    /// priority list; the annotation-supplied title is captured at
    /// `PresentView` time (`extract_title`).
    ///
    /// C1b puts the window's *own* live title on top: it is the only source
    /// that tracks document state, and clearing it falls back to the
    /// launcher's annotation title rather than to blank chrome.
    fn title_for(&self, id: &TileId) -> String {
        let Some(tile) = self.tiles.get(id) else { return String::new() };
        if let Some(ref title) = tile.client_title {
            return title.clone();
        }
        if let Some(ref title) = tile.title {
            return title.clone();
        }
        tile.component_url.as_deref().and_then(crate::snapshot::app_id_from_url).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{ring, shadow};

    /// C5a §10.1 — the behaviour-preservation identity, and the whole proof
    /// that the frame refactor changed nothing: for every window, the frame's
    /// translation plus each child's constant local offset equals the absolute
    /// position that layout used before the frame existed.
    #[test]
    fn frame_local_offsets_reproduce_the_absolute_positions() {
        let chrome = ChromeConfig::default();
        let geom = shadow::ShadowGeometry::new(24, chrome.corner_radius, chrome.shadow_offset_y);
        let dy = chrome.shadow_offset_y;

        for (x, y) in [(0, 0), (37, -11), (-903, 640), (1919, 1079)] {
            for (w, h) in [(1u32, 1u32), (60, 40), (400, 300), (1920, 1080)] {
                for mode in [WindowMode::Floating, WindowMode::Tiled] {
                    let rect = Rect { x, y, w, h };
                    // The frame carries the window's own origin.
                    let frame = (rect.x, rect.y);

                    // Body viewport.
                    let local = chrome.viewport_local_offset(mode, DecorationMode::Ssd);
                    let absolute = chrome.viewport_rect_for(rect, mode, DecorationMode::Ssd);
                    assert_eq!(
                        (frame.0 + local.0, frame.1 + local.1),
                        (absolute.x, absolute.y),
                        "viewport {rect:?} {mode:?}"
                    );

                    // C3's shadow root: it was placed absolutely by
                    // `root_translation`; the same point must fall out of the
                    // frame plus a constant.
                    let shadow_local = shadow::local_translation(geom, dy);
                    let shadow_absolute = shadow::root_translation(rect, geom, dy);
                    assert_eq!(
                        (frame.0 + shadow_local.0, frame.1 + shadow_local.1),
                        shadow_absolute,
                        "shadow {rect:?}"
                    );

                    // C5's ring root and B3's title tile both sat at the
                    // window origin, so their local offset is the origin.
                    assert_eq!(ring::local_translation(), (0, 0));
                    assert_eq!(
                        (frame.0 + ring::local_translation().0, frame.1),
                        (rect.x, rect.y),
                        "ring {rect:?}"
                    );
                }
            }
        }
    }

    /// C6: a client-decorated window fills its **whole cell**, so its own
    /// rounded corners are centred on the same origin the WM rounds the ring
    /// about. While the two differed by `floating_border`, the arcs did not
    /// nest and a one-pixel crescent of desktop showed through inside the ring.
    #[test]
    fn frame_csd_window_fills_the_whole_cell() {
        let chrome = ChromeConfig::default();
        let cell = Rect { x: 40, y: 90, w: 400, h: 300 };
        for mode in [WindowMode::Floating, WindowMode::Tiled] {
            let csd = chrome.viewport_rect_for(cell, mode, DecorationMode::Csd);
            assert_eq!(csd, cell, "a CSD {mode:?} window must fill its cell");
            assert_eq!(chrome.viewport_local_offset(mode, DecorationMode::Csd), (0, 0));
        }
        // SSD is untouched: its client sits inside the gutter the ring fills.
        let ssd = chrome.viewport_rect_for(cell, WindowMode::Floating, DecorationMode::Ssd);
        assert_eq!(ssd.x, cell.x + chrome.floating_border as i32);
        assert_eq!(ssd.y, cell.y + chrome.title_bar_height as i32);
    }

    /// The offsets really are constants: nothing about a window's position or
    /// size may leak into them, or a move would stop being one call.
    #[test]
    fn frame_local_offsets_are_independent_of_geometry() {
        let chrome = ChromeConfig::default();
        for mode in [WindowMode::Floating, WindowMode::Tiled] {
            let first = chrome.viewport_local_offset(mode, DecorationMode::Ssd);
            for (x, y, w, h) in [(0, 0, 10u32, 10u32), (-500, 900, 4000, 4000)] {
                let _ = Rect { x, y, w, h };
                assert_eq!(
                    chrome.viewport_local_offset(mode, DecorationMode::Ssd),
                    first,
                    "{mode:?}"
                );
            }
        }
        // Both modes inset by the border (C8 QA, 2026-09-12: the ring's
        // rounded bottom corners need the gutter in tiling mode too) and both
        // clear the title bar.
        let title_h = chrome.title_bar_height as i32;
        assert_eq!(
            chrome.viewport_local_offset(WindowMode::Tiled, DecorationMode::Ssd),
            (chrome.floating_border as i32, title_h)
        );
        assert_eq!(
            chrome.viewport_local_offset(WindowMode::Floating, DecorationMode::Ssd),
            (chrome.floating_border as i32, title_h)
        );
    }
}
