// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T2: one Inspect node per window, `root/windows/by_id/<id>`, so a test can
//! wait on what the window manager has actually done -- a window's state,
//! focus, workspace and rect -- instead of sleeping.
//!
//! `<id>` is E0's `WindowInfo.id`, the number `wm-ctl windows` prints, so a
//! test can name a window either way. Each node carries:
//!
//! ```text
//! app_id     string   set once, when the node is created
//! state      string   "normal" | "minimized" | "maximized" | "fullscreen" | "snapped"
//! focused    uint     0 / 1
//! workspace  uint     0-based
//! visible    uint     1 if the last layout pass put it on screen
//! x, y       int      the window's outer rect (title bar included), device
//! w, h       uint     pixels -- the rect of the last pass that placed it
//! ```
//!
//! Written from the end of `layout_tiles`, which every change to these facts
//! runs through (D4 made focus a layout input, A6 state changes lay out, a
//! workspace switch lays out). Each property is written **only when it
//! changed**, so a pass that moved nothing writes nothing; a drag writes four
//! integers per frame for the one window moving. Like the rest of the WM's
//! Inspect tree it is write-only: the WM never reads it back.

use std::collections::HashMap;

use fuchsia_inspect::{IntProperty, Node, Property, StringProperty, UintProperty};

use crate::layout::WindowState;
use crate::layout::tiling::Rect;

/// What one window looks like to a test, as of one layout pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFacts {
    pub state: WindowState,
    pub focused: bool,
    pub workspace: u32,
    /// `Some` when this pass placed the window on screen.
    pub rect: Option<Rect>,
    /// S3.3: the id of the window this one is a dialog of.
    pub transient_for: Option<u64>,
}

/// The string a test matches on. A `&'static str`, so a state change writes
/// a constant and allocates nothing. Snapped windows report the one word;
/// the edge and fraction are visible in the rect.
pub fn state_name(state: WindowState) -> &'static str {
    match state {
        WindowState::Normal => "normal",
        WindowState::Minimized => "minimized",
        WindowState::Maximized => "maximized",
        WindowState::Fullscreen => "fullscreen",
        WindowState::Snapped(..) => "snapped",
    }
}

struct Entry {
    _node: Node,
    _app_id: StringProperty,
    state: StringProperty,
    focused: UintProperty,
    workspace: UintProperty,
    visible: UintProperty,
    x: IntProperty,
    y: IntProperty,
    w: UintProperty,
    h: UintProperty,
    /// S3.3: the parent's id, 0 for an ordinary window.
    transient_for: UintProperty,
    /// What the properties currently say, so unchanged facts are not
    /// rewritten. `None` until the first write.
    shown: Option<WindowFacts>,
    /// The rect last published, kept across passes that do not place the
    /// window (minimized, another workspace) so the node keeps saying where
    /// it was.
    rect: Option<Rect>,
    /// Stamped by each `sync`; entries a pass did not mention are removed.
    generation: u64,
}

impl Entry {
    fn new(parent: &Node, id: u64, app_id: &str) -> Self {
        let node = parent.create_child(id.to_string());
        Self {
            _app_id: node.create_string("app_id", app_id),
            state: node.create_string("state", ""),
            focused: node.create_uint("focused", 0),
            workspace: node.create_uint("workspace", 0),
            visible: node.create_uint("visible", 0),
            x: node.create_int("x", 0),
            y: node.create_int("y", 0),
            w: node.create_uint("w", 0),
            h: node.create_uint("h", 0),
            transient_for: node.create_uint("transient_for", 0),
            _node: node,
            shown: None,
            rect: None,
            generation: 0,
        }
    }

    fn write(&mut self, facts: WindowFacts) {
        let prev = self.shown;
        let changed = |f: fn(&WindowFacts) -> bool| prev.map_or(true, |p| f(&p) != f(&facts));
        if prev.map_or(true, |p| p.state != facts.state) {
            self.state.set(state_name(facts.state));
        }
        if changed(|f| f.focused) {
            self.focused.set(facts.focused as u64);
        }
        if prev.map_or(true, |p| p.workspace != facts.workspace) {
            self.workspace.set(facts.workspace as u64);
        }
        if prev.map_or(true, |p| p.transient_for != facts.transient_for) {
            self.transient_for.set(facts.transient_for.unwrap_or(0));
        }
        if changed(|f| f.rect.is_some()) {
            self.visible.set(facts.rect.is_some() as u64);
        }
        if let Some(r) = facts.rect {
            if self.rect != Some(r) {
                let old = self.rect;
                if old.map_or(true, |o| o.x != r.x) {
                    self.x.set(r.x as i64);
                }
                if old.map_or(true, |o| o.y != r.y) {
                    self.y.set(r.y as i64);
                }
                if old.map_or(true, |o| o.w != r.w) {
                    self.w.set(r.w as u64);
                }
                if old.map_or(true, |o| o.h != r.h) {
                    self.h.set(r.h as u64);
                }
                self.rect = Some(r);
            }
        }
        self.shown = Some(facts);
    }
}

/// The `root/windows/by_id` subtree.
pub struct WindowInspect {
    node: Node,
    entries: HashMap<u64, Entry>,
    generation: u64,
}

impl WindowInspect {
    /// `parent` is the WM's `root/windows` node.
    pub fn new(parent: &Node) -> Self {
        Self { node: parent.create_child("by_id"), entries: HashMap::new(), generation: 0 }
    }

    /// Whether `id` already has a node (so its app id need not be built).
    pub fn contains(&self, id: u64) -> bool {
        self.entries.contains_key(&id)
    }

    /// Mirror one layout pass: every window that exists, by id, with its app
    /// id when it is new to the mirror (`None` otherwise; it is set once).
    pub fn sync(&mut self, windows: impl IntoIterator<Item = (u64, WindowFacts, Option<String>)>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        for (id, facts, app_id) in windows {
            let node = &self.node;
            let entry = self
                .entries
                .entry(id)
                .or_insert_with(|| Entry::new(node, id, app_id.as_deref().unwrap_or("")));
            entry.write(facts);
            entry.generation = generation;
        }
        // A window that has gone takes its node with it (dropping a Node
        // removes it from the published tree).
        self.entries.retain(|_, e| e.generation == generation);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::states::{SnapEdge, SnapFraction};
    use diagnostics_assertions::assert_data_tree;
    use fuchsia_inspect::Inspector;

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn facts(state: WindowState, focused: bool, r: Option<Rect>) -> WindowFacts {
        WindowFacts { state, focused, workspace: 0, rect: r, transient_for: None }
    }

    #[fuchsia::test]
    async fn mirrors_each_window_and_drops_the_ones_that_went() {
        let inspector = Inspector::default();
        let mut wi = WindowInspect::new(inspector.root());
        wi.sync([
            (
                1,
                facts(WindowState::Normal, true, Some(rect(52, 100, 538, 538))),
                Some("cosmic_hello_app".into()),
            ),
            // S3.3: window 2 is a dialog of window 1.
            (
                2,
                WindowFacts {
                    transient_for: Some(1),
                    ..facts(WindowState::Minimized, false, None)
                },
                Some("gallery".into()),
            ),
        ]);
        assert_data_tree!(inspector, root: {
            by_id: {
                "1": {
                    app_id: "cosmic_hello_app", state: "normal", focused: 1u64,
                    workspace: 0u64, visible: 1u64,
                    x: 52i64, y: 100i64, w: 538u64, h: 538u64, transient_for: 0u64,
                },
                "2": {
                    app_id: "gallery", state: "minimized", focused: 0u64,
                    workspace: 0u64, visible: 0u64,
                    x: 0i64, y: 0i64, w: 0u64, h: 0u64, transient_for: 1u64,
                },
            }
        });

        // Window 2 closes; window 1 is maximized and moves.
        // An existing window's app id is not re-sent, and must survive.
        wi.sync([(1, facts(WindowState::Maximized, true, Some(rect(0, 0, 1920, 1080))), None)]);
        assert_eq!(wi.len(), 1);
        assert_data_tree!(inspector, root: {
            by_id: {
                "1": {
                    app_id: "cosmic_hello_app", state: "maximized", focused: 1u64,
                    workspace: 0u64, visible: 1u64,
                    x: 0i64, y: 0i64, w: 1920u64, h: 1080u64, transient_for: 0u64,
                },
            }
        });
    }

    #[fuchsia::test]
    async fn an_unplaced_window_keeps_its_last_rect() {
        let inspector = Inspector::default();
        let mut wi = WindowInspect::new(inspector.root());
        wi.sync([(
            7,
            facts(WindowState::Normal, true, Some(rect(10, 20, 30, 40))),
            Some("a".into()),
        )]);
        wi.sync([(7, facts(WindowState::Minimized, false, None), None)]);
        assert_data_tree!(inspector, root: {
            by_id: {
                "7": {
                    app_id: "a", state: "minimized", focused: 0u64, workspace: 0u64,
                    visible: 0u64, x: 10i64, y: 20i64, w: 30u64, h: 40u64, transient_for: 0u64,
                },
            }
        });
    }

    #[test]
    fn state_names() {
        assert_eq!(state_name(WindowState::Normal), "normal");
        assert_eq!(state_name(WindowState::Snapped(SnapEdge::Left, SnapFraction::Half)), "snapped");
    }
}
