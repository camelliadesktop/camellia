// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F6: the workspace indicator's model -- one numbered rectangle per
//! workspace, each current, occupied (it has a visible window) or empty;
//! the hover label's text; the wheel's step. Pure.
//! See //src/camellia/documentation/f6_workspace_indicator.md.

use camellia_l10n::fl;
use winit_fuchsia_runtime::shell::{WindowState, WindowSummary};

/// How one workspace's rectangle looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The active workspace: an accent fill.
    Current,
    /// Has a visible window: an accent tint.
    Occupied,
    /// No visible window: a dimmed number.
    Empty,
}

impl Look {
    pub fn name(self) -> &'static str {
        match self {
            Look::Current => "current",
            Look::Occupied => "occupied",
            Look::Empty => "empty",
        }
    }
}

/// Visible (not minimized) windows per workspace, `count` long. A window on
/// a workspace beyond `count` (a count just lowered) is ignored.
pub fn visible(windows: &[WindowSummary], count: u32) -> Vec<u32> {
    let mut per = vec![0u32; count as usize];
    for w in windows.iter().filter(|w| w.state != WindowState::Minimized) {
        if let Some(n) = per.get_mut(w.workspace as usize) {
            *n += 1;
        }
    }
    per
}

/// Each workspace's look: the active one is current whatever it holds.
pub fn looks(active: u32, visible: &[u32]) -> Vec<Look> {
    visible
        .iter()
        .enumerate()
        .map(|(i, n)| match (i as u32 == active, *n) {
            (true, _) => Look::Current,
            (false, 0) => Look::Empty,
            (false, _) => Look::Occupied,
        })
        .collect()
}

/// The hover label: "Workspace 2 -- 3 windows", "-- 1 window", "-- empty".
pub fn label(index: u32, visible: u32) -> String {
    let number = index + 1;
    match visible {
        0 => fl!("workspace-empty", number = number),
        count => fl!("workspace-windows", number = number, count = count),
    }
}

/// The rectangle under `x` (relative to the indicator's left edge), with
/// rectangles `width` wide and `gap` apart; `None` in a gap or past the
/// last.
pub fn index_at(x: f32, count: u32, width: f32, gap: f32) -> Option<u32> {
    if x < 0.0 {
        return None;
    }
    let pitch = width + gap;
    let i = (x / pitch).floor();
    (i < count as f32 && x - i * pitch < width).then_some(i as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(workspace: u32, state: WindowState) -> WindowSummary {
        WindowSummary {
            id: 0,
            title: String::new(),
            app_id: String::new(),
            state,
            workspace,
            focused: false,
            attention: false,
        }
    }

    #[test]
    fn minimized_windows_do_not_occupy_a_workspace() {
        let windows = [
            window(0, WindowState::Normal),
            window(0, WindowState::Maximized),
            window(1, WindowState::Minimized),
            window(2, WindowState::Fullscreen),
            window(9, WindowState::Normal),
        ];
        assert_eq!(visible(&windows, 4), [2, 0, 1, 0], "minimized and out-of-range ignored");
    }

    #[test]
    fn the_active_workspace_is_current_whatever_it_holds() {
        use Look::*;
        assert_eq!(looks(1, &[2, 0, 1, 0]), [Occupied, Current, Occupied, Empty]);
        assert_eq!(looks(0, &[3, 0]), [Current, Empty]);
        assert_eq!(Look::Occupied.name(), "occupied");
    }

    #[test]
    fn the_label_counts_visible_windows() {
        assert_eq!(camellia_l10n::plain(&label(1, 3)), "Workspace 2 \u{2014} 3 windows");
        assert_eq!(camellia_l10n::plain(&label(0, 1)), "Workspace 1 \u{2014} 1 window");
        assert_eq!(camellia_l10n::plain(&label(3, 0)), "Workspace 4 \u{2014} empty");
    }

    #[test]
    fn the_pointer_is_over_a_rectangle_or_a_gap() {
        assert_eq!(index_at(0.0, 4, 22.0, 4.0), Some(0));
        assert_eq!(index_at(21.9, 4, 22.0, 4.0), Some(0));
        assert_eq!(index_at(23.0, 4, 22.0, 4.0), None, "the gap");
        assert_eq!(index_at(26.0, 4, 22.0, 4.0), Some(1));
        assert_eq!(index_at(3.0 * 26.0 + 10.0, 4, 22.0, 4.0), Some(3));
        assert_eq!(index_at(4.0 * 26.0 + 1.0, 4, 22.0, 4.0), None, "past the last");
        assert_eq!(index_at(-1.0, 4, 22.0, 4.0), None);
    }
}
