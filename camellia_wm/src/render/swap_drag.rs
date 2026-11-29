// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A14 — dragging a tiled window's header to swap it with another: the pure
//! half.
//!
//! The mouse counterpart of [D2e](../../../documentation/d2e_tiling_swap.md)'s
//! `Mod+Shift+H/J/K/L`. Everything about *what the gesture means* lives here —
//! which cell is under the pointer, where the dragged window visually is, and
//! which window it must be raised over — so it can be tested without a
//! compositor. `wm.rs` and `pointer.rs` own the grab state machine and the
//! Flatland calls.
//!
//! Design:
//! [documentation/a14_tiling_swap_drag.md](../../../documentation/a14_tiling_swap_drag.md).

use crate::layout::stacking::Layer;
use crate::layout::{Placement, Rect, TileId, WindowMode};

/// One candidate drop cell: a tiled window and the rect it occupies.
///
/// Deliberately the window's **model** rect and not what is on screen. The
/// dragged window flies around without its rect changing, so the pointer
/// returning over its origin cell reads as "no target" by itself, and every
/// other window stays a stable target while the dragged one moves over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropCell {
    pub id: TileId,
    pub rect: Rect,
}

/// The cells a drag may be dropped on, from the hit list.
///
/// Floating windows are excluded rather than merely unlikely: tiling mode has
/// no floating windows at all (D2e §10.1), and a gesture that could swap a
/// tiled window with one would be the only way to reach a state nothing else
/// supports.
pub fn drop_cells(windows: &[(TileId, Rect, WindowMode)]) -> Vec<DropCell> {
    windows
        .iter()
        .filter(|(_, _, mode)| *mode == WindowMode::Tiled)
        .map(|(id, rect, _)| DropCell { id: id.clone(), rect: *rect })
        .collect()
}

/// The cell `(x, y)` is over, excluding the window being dragged.
///
/// `None` when the pointer is over the dragged window's own cell, over a gap
/// between cells, or off the work area — all three of which mean the same thing
/// to the caller ("release here changes nothing") and so are deliberately not
/// distinguished.
pub fn drop_target(cells: &[DropCell], dragged: &TileId, x: i32, y: i32) -> Option<TileId> {
    cells.iter().find(|c| &c.id != dragged && contains(c.rect, x, y)).map(|c| c.id.clone())
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w as i32 && y < r.y + r.h as i32
}

/// Where the dragged window visually is: its cell, displaced by the drag.
///
/// This is the `before` rect the release hands to the transition, which is what
/// makes the window animate from **where the user let go** rather than from the
/// cell it never left. The rounding is the same one `WindowFrame` applies to
/// the composed translation, so the rect matches the pixels.
pub fn visual_rect(cell: Rect, offset: (f32, f32)) -> Rect {
    Rect {
        x: cell.x + offset.0.round() as i32,
        y: cell.y + offset.1.round() as i32,
        w: cell.w,
        h: cell.h,
    }
}

/// The window a dragged one must be raised over to clear **every** app window
/// while staying under the shell bands: the last placement in [`Layer::App`].
///
/// D2e's keyboard swap raises over a single partner, which is all it needs.
/// A drag passes over anything, so it needs the whole band — but it must still
/// not pass the band, which is why this returns a window to raise *over* rather
/// than "put it last". `None` when the dragged window is already the only app
/// window, or is itself the last one, in which case there is nothing to do.
pub fn raise_ceiling(placements: &[Placement], dragged: &TileId) -> Option<TileId> {
    let last = placements.iter().rev().find(|p| p.layer == Layer::App)?;
    (&last.id != dragged).then(|| last.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    /// The three-window layout the whole feature is judged against: one window
    /// filling the left half, two stacked on the right. Same shape that found
    /// D2e's teleport bug.
    fn cells() -> Vec<DropCell> {
        vec![
            DropCell { id: tid("left"), rect: rect(0, 0, 960, 1080) },
            DropCell { id: tid("top_right"), rect: rect(960, 0, 960, 540) },
            DropCell { id: tid("bottom_right"), rect: rect(960, 540, 960, 540) },
        ]
    }

    /// §6.1 — the pointer picks the cell it is inside.
    #[test]
    fn swap_drag_target_is_the_cell_under_the_pointer() {
        let c = cells();
        assert_eq!(drop_target(&c, &tid("left"), 1200, 200), Some(tid("top_right")));
        assert_eq!(drop_target(&c, &tid("left"), 1200, 800), Some(tid("bottom_right")));
        assert_eq!(drop_target(&c, &tid("top_right"), 400, 400), Some(tid("left")));
    }

    /// §6.1 — **the dragged window is never its own target.** This is what makes
    /// "dragged it out and brought it back" a no-op with no special case: the
    /// window's model rect never moved, so the pointer over its origin cell
    /// finds only itself, which is excluded.
    #[test]
    fn swap_drag_never_targets_the_dragged_window() {
        let c = cells();
        for (x, y) in [(0, 0), (400, 400), (959, 1079)] {
            assert_eq!(drop_target(&c, &tid("left"), x, y), None, "({x}, {y})");
        }
    }

    /// §6.2 — outside every cell is no target, and the three ways to be outside
    /// all mean the same thing to the caller.
    #[test]
    fn swap_drag_off_the_cells_is_no_target() {
        let c = cells();
        // Past the right edge, past the bottom, and negative.
        assert_eq!(drop_target(&c, &tid("left"), 1920, 500), None);
        assert_eq!(drop_target(&c, &tid("left"), 1000, 1080), None);
        assert_eq!(drop_target(&c, &tid("left"), -1, 500), None);
        // A gap between cells: nothing claims it.
        let gapped = vec![
            DropCell { id: tid("a"), rect: rect(0, 0, 400, 400) },
            DropCell { id: tid("b"), rect: rect(500, 0, 400, 400) },
        ];
        assert_eq!(drop_target(&gapped, &tid("a"), 450, 200), None);
    }

    /// §6.3 — a floating window is never a drop target, so the gesture cannot
    /// produce a tiled/floating swap even if the two were co-resident.
    #[test]
    fn swap_drag_only_tiled_windows_are_cells() {
        let windows = vec![
            (tid("tiled"), rect(0, 0, 960, 1080), WindowMode::Tiled),
            (tid("floater"), rect(960, 0, 400, 300), WindowMode::Floating),
        ];
        let c = drop_cells(&windows);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, tid("tiled"));
        // A pointer squarely inside the floating window finds nothing.
        assert_eq!(drop_target(&c, &tid("tiled"), 1100, 150), None);
    }

    /// §6.4 — **the handoff identity**, which is §2.6's pixel-continuity claim
    /// stated as arithmetic: the entry offset the release transition applies is
    /// exactly the drag offset it just cleared, so the window does not move on
    /// the frame the drag ends.
    #[test]
    fn swap_drag_handoff_is_continuous() {
        use crate::render::transitions::geometry_entry;
        let cell = rect(960, 0, 960, 540);
        for offset in [(-300.0, 120.0), (17.0, -4.0), (-1.0, 0.0), (640.0, 480.0)] {
            let visual = visual_rect(cell, offset);
            let Some(entry) = geometry_entry(visual, cell) else {
                // Sub-threshold moves are declined, and then there is nothing
                // to be continuous with -- the offset is already negligible.
                assert!(offset.0.abs() < 2.0 && offset.1.abs() < 2.0, "{offset:?}");
                continue;
            };
            assert_eq!(
                entry.offset,
                (offset.0.round(), offset.1.round()),
                "the transition must resume exactly where the drag left off ({offset:?})"
            );
            // And a return is a pure move: the cell's size never changed.
            assert_eq!(entry.scale, (1.0, 1.0));
        }
    }

    /// §6.5 — the raise ceiling is the last **app** window, never a shell one,
    /// so a dragged window clears everything it can pass over and nothing it
    /// cannot. D2e raised over one partner; a drag needs the whole band.
    #[test]
    fn swap_drag_raise_ceiling_stops_at_the_app_band() {
        let p = |id: &str, layer: Layer| Placement {
            id: tid(id),
            rect: rect(0, 0, 100, 100),
            mode: WindowMode::Tiled,
            layer,
            z: 0,
            focused: false,
        };
        let placements = vec![
            p("wallpaper", Layer::Background),
            p("a", Layer::App),
            p("b", Layer::App),
            p("c", Layer::App),
            p("panel", Layer::Top),
        ];
        // Dragging any app window raises it over the last app window.
        assert_eq!(raise_ceiling(&placements, &tid("a")), Some(tid("c")));
        assert_eq!(raise_ceiling(&placements, &tid("b")), Some(tid("c")));
        // ...except the last one itself, which has nothing to climb over.
        assert_eq!(raise_ceiling(&placements, &tid("c")), None);
        // Never the panel, whatever is dragged.
        for id in ["a", "b", "c"] {
            assert_ne!(raise_ceiling(&placements, &tid(id)), Some(tid("panel")));
        }
        // A lone app window has nothing to do.
        assert_eq!(raise_ceiling(&[p("only", Layer::App)], &tid("only")), None);
        // No app windows at all: nothing to raise over, and in particular not
        // the panel -- which is the whole point of asking for the band's last
        // member rather than the order's.
        assert_eq!(raise_ceiling(&[p("panel", Layer::Top)], &tid("x")), None);
    }
}
