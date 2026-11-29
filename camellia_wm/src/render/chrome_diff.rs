// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B3 + B5 — per-window chrome deltas.
//!
//! Under B3 each window owns its own Flatland chrome transform + image, so a
//! layout change is applied per window instead of re-rasterizing one
//! full-screen buffer. [`diff`] classifies the change to each window between
//! two arrangements into a [`WindowDelta`], and B5 is the policy that most of
//! those deltas are realized as **GPU compositor transform ops**
//! (`SetTranslation` / `SetScale` / `SetOpacity`, all verified in
//! `flatland.fidl`) rather than CPU re-rasterization:
//!
//! | Delta | Realized as | Re-raster? |
//! |---|---|---|
//! | [`WindowDelta::Moved`] | `SetTranslation` | no |
//! | [`WindowDelta::Resized`] | `SetScale` proxy during drag; real size on commit | no during drag |
//! | [`WindowDelta::OpacityOnly`] (focus dim) | `SetOpacity` | **see below** |
//! | [`WindowDelta::Disappeared`] (hide/minimize/park) | `SetOpacity(0)` / off-screen `SetTranslation` | **no** |
//! | [`WindowDelta::Appeared`] | create/unhide + rasterize | yes (once) |
//! | [`WindowDelta::Restyled`] (mode change) | rasterize this tile only | yes (one small buffer) |
//!
//! The ROADMAP B5 acceptance ("focus/move/hide cause no chrome
//! re-rasterization") is directly checkable on [`diff`]'s output: a focus,
//! move, or hide produces only [`WindowDelta::is_transform_only`] deltas.
//!
//! **Focus is the one that changed (2026-08-25).** The diff is still correct —
//! a focus change alters no geometry, so `OpacityOnly` is what it *is* — but
//! the titlebar restyle made focus a **recolour**: libcosmic's rule is accent
//! contents when focused and grey when not, so the title text and all three
//! control glyphs are different pixels. `viewport.rs::reconcile_chrome_tiles`
//! therefore carries a companion check against the focus each tile was last
//! rastered with, exactly the shape C1 uses for [`retitled`], and one focus
//! change re-rasters exactly the two tiles involved. **Move and hide are
//! untouched and remain raster-free.** The cost is ~360 KB of memcpy per focus
//! change (one `display_width x title_bar_height` strip), against the
//! alternative of a second co-located tile per window at ~645 KB standing.
//!
//! Resource create/release is **not** here — a window absent from the
//! arrangement is *hidden* (parked, resources kept: A6 minimize / A9
//! workspace park), not destroyed. Genuine tile creation/destruction stays on
//! the `wm.rs` insert/dismiss paths.

use crate::layout::{Placement, Rect, TileId};

/// Opacity applied to an unfocused window's chrome for the B5 opacity-based
/// focus cue (so the common focus flick is transform-only, not a recolor
/// repaint). The accent-recolor cue is the separate C5 concern.
pub const UNFOCUSED_OPACITY: f32 = 0.82;
pub const FOCUSED_OPACITY: f32 = 1.0;

pub fn focus_opacity(focused: bool) -> f32 {
    if focused { FOCUSED_OPACITY } else { UNFOCUSED_OPACITY }
}

/// How one window's chrome changed between two arrangements.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowDelta {
    /// Present now, absent before: create the tile (if new) or unhide it, then
    /// rasterize once.
    Appeared(TileId),
    /// Absent now, present before: hide via `SetOpacity(0)` / off-screen
    /// translation. Resources are kept (park), not released.
    Disappeared(TileId),
    /// Same size, moved: `SetTranslation` by `(dx, dy)`. Transform-only.
    Moved { id: TileId, dx: i32, dy: i32 },
    /// Size changed: `SetScale` proxy during an interactive drag, real
    /// re-rasterization committed on release (D3). Carries old/new cells.
    Resized { id: TileId, from: Rect, to: Rect },
    /// Focus changed (no geometry change): `SetOpacity`. Transform-only.
    OpacityOnly { id: TileId, opacity: f32 },
    /// Mode changed (tiled<->floating: the border ring appears/disappears) or
    /// another pixel-affecting restyle: re-rasterize this one tile's small
    /// buffer (B2 damage), not the whole screen.
    Restyled(TileId),
}

impl WindowDelta {
    /// The window this delta targets.
    pub fn id(&self) -> &TileId {
        match self {
            WindowDelta::Appeared(id)
            | WindowDelta::Disappeared(id)
            | WindowDelta::Restyled(id)
            | WindowDelta::Moved { id, .. }
            | WindowDelta::Resized { id, .. }
            | WindowDelta::OpacityOnly { id, .. } => id,
        }
    }

    /// Whether this delta is realized purely through Flatland transform ops
    /// (no CPU chrome re-rasterization). `Resized` is transform-only *during*
    /// the drag (scale proxy); the real raster is a separate commit-on-release
    /// event, so it counts as transform-only here (ROADMAP B5 / D3).
    pub fn is_transform_only(&self) -> bool {
        matches!(
            self,
            WindowDelta::Moved { .. }
                | WindowDelta::OpacityOnly { .. }
                | WindowDelta::Disappeared(_)
                | WindowDelta::Resized { .. }
        )
    }
}

/// Classify the per-window change between `old` and `new` arrangements. Order
/// of the returned deltas is not significant (each targets a distinct window).
pub fn diff(old: &[Placement], new: &[Placement]) -> Vec<WindowDelta> {
    let mut deltas = Vec::new();

    for n in new {
        match old.iter().find(|o| o.id == n.id) {
            None => deltas.push(WindowDelta::Appeared(n.id.clone())),
            Some(o) => {
                if let Some(d) = classify_change(o, n) {
                    deltas.push(d);
                }
            }
        }
    }
    for o in old {
        if !new.iter().any(|n| n.id == o.id) {
            deltas.push(WindowDelta::Disappeared(o.id.clone()));
        }
    }
    deltas
}

/// Classify the change to a single window present in both arrangements, or
/// `None` if nothing that affects its chrome changed.
fn classify_change(o: &Placement, n: &Placement) -> Option<WindowDelta> {
    let size_changed = o.rect.w != n.rect.w || o.rect.h != n.rect.h;
    let moved = o.rect.x != n.rect.x || o.rect.y != n.rect.y;
    let mode_changed = o.mode != n.mode;
    let focus_changed = o.focused != n.focused;

    // Mode change (border ring appears/disappears) is a pixel change → the one
    // affordance that still re-rasterizes this tile. It subsumes move/focus.
    if mode_changed {
        return Some(WindowDelta::Restyled(n.id.clone()));
    }
    if size_changed {
        return Some(WindowDelta::Resized { id: n.id.clone(), from: o.rect, to: n.rect });
    }
    if moved {
        return Some(WindowDelta::Moved {
            id: n.id.clone(),
            dx: n.rect.x - o.rect.x,
            dy: n.rect.y - o.rect.y,
        });
    }
    if focus_changed {
        return Some(WindowDelta::OpacityOnly {
            id: n.id.clone(),
            opacity: focus_opacity(n.focused),
        });
    }
    None
}

/// C1: windows whose title text changed since it was last rastered.
///
/// A retitled window has identical geometry, so [`diff`] is silent about it —
/// the placement is byte-for-byte the same. This is the companion check that
/// keeps "one changed thing, one re-rastered tile" true for titles too, rather
/// than repainting every tile whenever any of them is renamed.
///
/// `rendered` is what each tile last drew; `current` is what it should draw.
/// A window absent from `rendered` (freshly created) is *not* reported here —
/// [`diff`] already classifies it `Appeared`, and reporting it twice would
/// make the caller's set-union hide a bug in either path.
pub fn retitled(
    rendered: &std::collections::HashMap<TileId, String>,
    current: &std::collections::HashMap<TileId, String>,
) -> Vec<TileId> {
    let mut out: Vec<TileId> = current
        .iter()
        .filter(|(id, title)| match rendered.get(*id) {
            Some(previous) => previous != *title,
            None => false,
        })
        .map(|(id, _)| id.clone())
        .collect();
    // Deterministic order: the caller folds this into a set, but a test (and a
    // log line) should never depend on hash iteration order.
    out.sort();
    out
}

/// True if applying `deltas` requires **no** chrome re-rasterization — the
/// ROADMAP B5 acceptance predicate for a focus/move/hide change.
pub fn is_all_transform_only(deltas: &[WindowDelta]) -> bool {
    deltas.iter().all(|d| d.is_transform_only())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Layer, WindowMode};

    fn place(id: &str, rect: Rect, mode: WindowMode, focused: bool) -> Placement {
        Placement { id: TileId(id.into()), rect, mode, layer: Layer::App, z: 0, focused }
    }

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn no_change_yields_nothing() {
        let a = vec![place("a", r(0, 0, 400, 300), WindowMode::Floating, true)];
        assert!(diff(&a, &a).is_empty());
    }

    #[test]
    fn move_is_transform_only() {
        let old = vec![place("a", r(0, 0, 400, 300), WindowMode::Floating, true)];
        let new = vec![place("a", r(50, 20, 400, 300), WindowMode::Floating, true)];
        let d = diff(&old, &new);
        assert_eq!(d, vec![WindowDelta::Moved { id: TileId("a".into()), dx: 50, dy: 20 }]);
        assert!(is_all_transform_only(&d)); // B5 acceptance: no re-raster
    }

    #[test]
    fn focus_flick_is_opacity_only_no_restyle() {
        let old = vec![
            place("a", r(0, 0, 400, 300), WindowMode::Floating, true),
            place("b", r(0, 400, 400, 300), WindowMode::Floating, false),
        ];
        let new = vec![
            place("a", r(0, 0, 400, 300), WindowMode::Floating, false),
            place("b", r(0, 400, 400, 300), WindowMode::Floating, true),
        ];
        let d = diff(&old, &new);
        // B5: focus change is pure SetOpacity, never a Restyled/Appeared repaint.
        assert!(is_all_transform_only(&d));
        assert!(d.iter().all(|x| matches!(x, WindowDelta::OpacityOnly { .. })));
        assert!(d.contains(&WindowDelta::OpacityOnly {
            id: TileId("a".into()),
            opacity: UNFOCUSED_OPACITY
        }));
        assert!(d.contains(&WindowDelta::OpacityOnly {
            id: TileId("b".into()),
            opacity: FOCUSED_OPACITY
        }));
    }

    #[test]
    fn hide_is_transform_only_disappear() {
        let old = vec![
            place("a", r(0, 0, 400, 300), WindowMode::Floating, true),
            place("b", r(0, 400, 400, 300), WindowMode::Floating, false),
        ];
        // b minimized / parked to another workspace: absent from arrangement.
        let new = vec![place("a", r(0, 0, 400, 300), WindowMode::Floating, true)];
        let d = diff(&old, &new);
        assert_eq!(d, vec![WindowDelta::Disappeared(TileId("b".into()))]);
        assert!(is_all_transform_only(&d)); // hide is transform-only, no release
    }

    /// C1 re-raster gating: a title change must mark exactly the retitled
    /// window, and nothing else. In particular a focus flick — which is where
    /// B5's "no raster" guarantee is most visible — must not drag text
    /// rasterization in with it.
    #[test]
    fn retitled_reports_only_the_windows_whose_text_changed() {
        use std::collections::HashMap;
        let rendered: HashMap<TileId, String> = [
            (TileId("a".into()), "Editor".to_string()),
            (TileId("b".into()), "Terminal".to_string()),
        ]
        .into_iter()
        .collect();

        // Nothing changed: no raster, however often the layout is reconciled.
        assert!(retitled(&rendered, &rendered).is_empty());

        // One window renamed: exactly that one.
        let mut current = rendered.clone();
        current.insert(TileId("b".into()), "Terminal - build".to_string());
        assert_eq!(retitled(&rendered, &current), vec![TileId("b".into())]);

        // A brand-new window is `Appeared`'s job, not ours.
        let mut appeared = rendered.clone();
        appeared.insert(TileId("c".into()), "Files".to_string());
        assert!(retitled(&rendered, &appeared).is_empty());

        // A window that went away is not reported either.
        let mut gone = rendered.clone();
        gone.remove(&TileId("a".into()));
        assert!(retitled(&rendered, &gone).is_empty());
    }

    #[test]
    fn appear_and_restyle_require_raster() {
        let old = vec![place("a", r(0, 0, 400, 300), WindowMode::Tiled, true)];
        let new = vec![
            place("a", r(0, 0, 400, 300), WindowMode::Floating, true), // mode change
            place("b", r(0, 400, 400, 300), WindowMode::Tiled, false), // appeared
        ];
        let d = diff(&old, &new);
        assert!(d.contains(&WindowDelta::Restyled(TileId("a".into()))));
        assert!(d.contains(&WindowDelta::Appeared(TileId("b".into()))));
        assert!(!is_all_transform_only(&d));
    }

    #[test]
    fn resize_carries_old_and_new() {
        let old = vec![place("a", r(0, 0, 400, 300), WindowMode::Floating, true)];
        let new = vec![place("a", r(0, 0, 500, 350), WindowMode::Floating, true)];
        let d = diff(&old, &new);
        assert_eq!(
            d,
            vec![WindowDelta::Resized {
                id: TileId("a".into()),
                from: r(0, 0, 400, 300),
                to: r(0, 0, 500, 350),
            }]
        );
        // Transform-only during drag (scale proxy); real raster commits on release.
        assert!(is_all_transform_only(&d));
    }
}
