// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The pure window/workspace snapshot behind `camellia.window` (ROADMAP E0).
//!
//! A snapshot is a plain, comparable description of every window the shell is
//! allowed to see. It is derived from the layout model
//! ([`WorkspaceSet`](crate::layout::WorkspaceSet)) plus a little per-tile
//! metadata `wm.rs` holds (component URL, attention flag), and nothing else —
//! no Flatland, no FIDL, no I/O — so the ordering, truncation, and
//! change-detection rules are all unit-testable off-device.
//!
//! Change detection is `PartialEq` on the snapshot itself rather than a
//! hand-maintained dirty flag: every mutation site in `wm.rs` already funnels
//! through the message loop, so comparing the freshly built snapshot against
//! the one last delivered is both simpler and impossible to forget to update.
//! It costs nothing when no client is watching, because `wm.rs` only builds a
//! snapshot when at least one watcher is parked.
//!
//! A18: and it costs little when nothing changed. `wm.rs` runs after every
//! message, most of which (pointer samples, frame callbacks, buffer releases)
//! change nothing a shell can see, so before building it hashes the snapshot's
//! **inputs** with [`fingerprint`] -- no string is cloned, no map built -- and
//! skips the build when the hash is the one it last published. Both walk the
//! model through one function, [`walk`], so an input the rows start reading
//! is an input the fingerprint hashes, by construction.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use crate::layout::{TileId, WindowState, WorkspaceSet};

/// Cap on windows in one `WatchWindows` response, mirroring
/// `camellia.window/MAX_WINDOWS`.
pub const MAX_WINDOWS: usize = 128;

/// Per-tile metadata the layout model does not carry: what `wm.rs` knows
/// about the client behind a window. Borrowed, so a lookup copies nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MetaRef<'a> {
    /// P1a: the app id the WM recorded at `PresentView` (the element's name,
    /// else its URL's resource leaf).
    pub app_id: Option<&'a str>,
    pub attention: bool,
    pub title: Option<&'a str>,
}

/// The owned form, for the tests' fixtures.
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowMeta {
    /// The window's app id, when it has one.
    pub app_id: Option<String>,
    /// Whether the window is requesting attention (a declined `ActivateSelf`).
    pub attention: bool,
    /// C1b: the window's title, resolved by the same priority the chrome uses
    /// (the window's own `SetTitle` over its launcher's annotation). `None`
    /// falls back to the application identity, which is all C1 had.
    pub title: Option<String>,
}

/// One window in a snapshot — the pure mirror of `camellia.window/WindowInfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRow {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub state: WindowState,
    pub workspace: u32,
    pub focused: bool,
    pub attention: bool,
    /// S3.3: the id of the window this one is a transient (a dialog) of.
    pub transient_for: Option<u64>,
}

/// F10: what `DesktopControl.Watch` answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopRow {
    pub tiling: bool,
    pub keep_screen_on: bool,
}

/// A12: the pure mirror of `camellia.window/LayoutInfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutRow {
    pub active_name: String,
    pub active_label: String,
    pub order: Vec<String>,
}

/// The pure mirror of `camellia.window/WorkspacesInfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspacesRow {
    pub count: u32,
    pub active: u32,
    pub occupancy: Vec<u32>,
}

/// Assigns each tile a stable, never-reused `uint64` window id.
///
/// The layout model keys windows by an opaque random string ([`TileId`]);
/// shells want a compact handle they can pass back to `Activate`/`Close`.
/// Ids start at 1 so `0` is never a valid window.
#[derive(Debug, Default)]
pub struct WindowIdRegistry {
    next: u64,
    ids: HashMap<TileId, u64>,
}

impl WindowIdRegistry {
    pub fn new() -> Self {
        WindowIdRegistry { next: 1, ids: HashMap::new() }
    }

    /// The id for `tile`, assigning one on first use.
    pub fn id_for(&mut self, tile: &TileId) -> u64 {
        if let Some(id) = self.ids.get(tile) {
            return *id;
        }
        // `next` starts at 0 for a `Default`-constructed registry; keep 0
        // reserved either way.
        self.next = self.next.max(1);
        let id = self.next;
        self.next += 1;
        self.ids.insert(tile.clone(), id);
        id
    }

    /// The id for `tile` if one was already assigned (no assignment).
    /// Used by the tests today; E3's dock will want it to address a window it
    /// already knows about without minting an id for a stale tile.
    #[allow(dead_code)]
    pub fn lookup(&self, tile: &TileId) -> Option<u64> {
        self.ids.get(tile).copied()
    }

    /// The tile an id refers to, if it is still live.
    pub fn tile_for(&self, id: u64) -> Option<&TileId> {
        self.ids.iter().find(|(_, v)| **v == id).map(|(k, _)| k)
    }

    /// Drop `tile`'s id when its window goes away. The id is never reissued.
    pub fn forget(&mut self, tile: &TileId) {
        self.ids.remove(tile);
    }
}

/// The application identity for a component URL: the resource leaf, so
/// `fuchsia-pkg://fuchsia.com/cosmic_hello_app#meta/cosmic_hello_app.cm`
/// becomes `cosmic_hello_app`.
pub fn app_id_from_url(url: &str) -> Option<String> {
    let leaf = match url.rsplit_once('#') {
        Some((_, fragment)) => fragment.rsplit('/').next().unwrap_or(fragment),
        None => url.rsplit('/').next().unwrap_or(url),
    };
    let leaf = leaf.strip_suffix(".cm").unwrap_or(leaf);
    if leaf.is_empty() { None } else { Some(leaf.to_string()) }
}

#[cfg(test)]
impl WindowMeta {
    fn as_ref(&self) -> MetaRef<'_> {
        MetaRef {
            app_id: self.app_id.as_deref(),
            attention: self.attention,
            title: self.title.as_deref(),
        }
    }
}

/// Every window the snapshot describes, in snapshot order, with everything a
/// row is derived from: `(tile, workspace, meta, state, focused)`.
///
/// Ordering is bottom-to-top in stacking order, inactive workspaces first (by
/// index) and the active workspace last, so the windows the user is actually
/// looking at sort highest. Within a workspace, mapped windows come in
/// stacking order and minimized ones follow, sorted by tile id so the result
/// never depends on hash iteration order (a snapshot that reordered itself
/// spontaneously would wake every parked watcher for nothing).
fn walk<'a>(
    set: &WorkspaceSet,
    meta: &impl Fn(&TileId) -> MetaRef<'a>,
    mut visit: impl FnMut(&TileId, u32, MetaRef<'a>, WindowState, bool),
) {
    let active = set.active_index();
    let order = (0..set.count()).filter(|i| *i != active).chain(std::iter::once(active));
    for index in order {
        let ws = match set.workspace(index) {
            Some(ws) => ws,
            None => continue,
        };
        let focused = ws.focused().cloned();
        let mapped: Vec<TileId> = ws.leaves().into_iter().map(|(id, _)| id).collect();
        let seen: HashSet<&TileId> = mapped.iter().collect();
        let mut minimized: Vec<TileId> =
            ws.window_ids().into_iter().filter(|id| !seen.contains(id)).collect();
        minimized.sort();

        for tile in mapped.iter().chain(minimized.iter()) {
            // Only the active workspace's focused window holds real keyboard
            // focus; an inactive workspace merely remembers where focus will
            // land when it is switched to.
            let is_focused = index == active && focused.as_ref() == Some(tile);
            visit(tile, index as u32, meta(tile), ws.state_of(tile), is_focused);
        }
    }
}

/// Build the window snapshot.
///
/// If more than [`MAX_WINDOWS`] windows exist the lowest-priority ones — the
/// bottom of the inactive workspaces — are dropped, so the response always
/// describes the topmost `MAX_WINDOWS`.
/// T2: every window, in snapshot order, with its workspace, state and focus --
/// what `root/windows/by_id` mirrors. [`walk`] without the metadata, so the
/// per-layout Inspect sync copies no title or URL.
pub fn visit_windows(set: &WorkspaceSet, mut visit: impl FnMut(&TileId, u32, WindowState, bool)) {
    walk(set, &|_| MetaRef::default(), |tile, workspace, _, state, focused| {
        visit(tile, workspace, state, focused)
    });
}

pub fn build_windows_with<'a>(
    set: &WorkspaceSet,
    ids: &mut WindowIdRegistry,
    meta: impl Fn(&TileId) -> MetaRef<'a>,
) -> Vec<WindowRow> {
    let mut rows = Vec::new();
    walk(set, &meta, |tile, workspace, m, state, focused| {
        let app_id = m.app_id.map(str::to_string).unwrap_or_else(|| tile.0.clone());
        let transient_for = set.transient_parent(tile).map(|p| ids.id_for(&p));
        rows.push(WindowRow {
            id: ids.id_for(tile),
            // C1b feeds the real title through the metadata; a window that
            // has never been titled still reports its application identity,
            // which is what a dock would show anyway.
            title: m.title.map(str::to_string).unwrap_or_else(|| app_id.clone()),
            app_id,
            state,
            workspace,
            focused,
            attention: m.attention,
            transient_for,
        });
    });
    if rows.len() > MAX_WINDOWS {
        rows.drain(..rows.len() - MAX_WINDOWS);
    }
    rows
}

/// [`build_windows_with`] over an owned metadata map (the tests' shape).
#[cfg(test)]
pub fn build_windows(
    set: &WorkspaceSet,
    ids: &mut WindowIdRegistry,
    meta: &HashMap<TileId, WindowMeta>,
) -> Vec<WindowRow> {
    build_windows_with(set, ids, |t| meta.get(t).map(WindowMeta::as_ref).unwrap_or_default())
}

/// A18: hash everything the window and workspace snapshots are derived from,
/// without building either. Equal fingerprints mean equal snapshots (up to a
/// 64-bit collision); the converse need not hold, which only costs a build.
pub fn fingerprint<'a>(
    set: &WorkspaceSet,
    meta: impl Fn(&TileId) -> MetaRef<'a>,
    hasher: &mut impl Hasher,
) {
    set.count().hash(hasher);
    set.active_index().hash(hasher);
    walk(set, &meta, |tile, workspace, m, state, focused| {
        (tile, workspace, m, state, focused, set.transient_parent(tile)).hash(hasher);
    });
}

/// Build the workspace snapshot: count, active index, and how many windows
/// (including minimized ones) live on each.
pub fn build_workspaces(set: &WorkspaceSet) -> WorkspacesRow {
    let occupancy = (0..set.count())
        .map(|i| set.workspace(i).map(|ws| ws.window_ids().len() as u32).unwrap_or(0))
        .collect();
    WorkspacesRow { count: set.count() as u32, active: set.active_index() as u32, occupancy }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn root() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 800 }
    }

    fn meta_with(url: &str) -> WindowMeta {
        WindowMeta { app_id: app_id_from_url(url), attention: false, title: None }
    }

    #[test]
    fn ids_are_stable_and_never_reused() {
        let mut ids = WindowIdRegistry::new();
        let a = ids.id_for(&tid("a"));
        let b = ids.id_for(&tid("b"));
        assert_ne!(a, b);
        assert_ne!(a, 0, "0 is reserved for 'no window'");
        // Stable across repeated lookups.
        assert_eq!(ids.id_for(&tid("a")), a);
        assert_eq!(ids.lookup(&tid("a")), Some(a));
        assert_eq!(ids.tile_for(b), Some(&tid("b")));
        // Forgetting frees the tile but never the id.
        ids.forget(&tid("a"));
        assert_eq!(ids.lookup(&tid("a")), None);
        assert_eq!(ids.tile_for(a), None);
        let c = ids.id_for(&tid("c"));
        assert_ne!(c, a);
        assert_ne!(c, b);
    }

    #[test]
    fn app_id_is_the_component_url_leaf() {
        assert_eq!(
            app_id_from_url("fuchsia-pkg://fuchsia.com/cosmic_hello_app#meta/cosmic_hello_app.cm")
                .as_deref(),
            Some("cosmic_hello_app")
        );
        assert_eq!(
            app_id_from_url("fuchsia-pkg://fuchsia.com/spinning_square#meta/spinning_square.cm")
                .as_deref(),
            Some("spinning_square")
        );
        // No fragment: fall back to the last path segment.
        assert_eq!(app_id_from_url("fuchsia-boot:///#bin/foo").as_deref(), Some("foo"));
        assert_eq!(app_id_from_url("").as_deref(), None);
    }

    #[test]
    fn snapshot_reports_state_workspace_and_focus() {
        let mut set = WorkspaceSet::new(2);
        set.insert(tid("a"), root());
        set.insert(tid("b"), root());
        set.focus(tid("b"));
        set.switch_to(1);
        set.insert(tid("c"), root());
        set.switch_to(0);

        let mut meta = HashMap::new();
        meta.insert(tid("a"), meta_with("fuchsia-pkg://fuchsia.com/app_a#meta/app_a.cm"));

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &meta);
        assert_eq!(rows.len(), 3);

        // Inactive workspace 1 sorts first, active workspace 0 last.
        assert_eq!(rows[0].workspace, 1);
        assert_eq!(rows[0].app_id, "c", "no app id falls back to the tile id");
        assert!(rows[1..].iter().all(|r| r.workspace == 0));

        let a = rows.iter().find(|r| r.app_id == "app_a").expect("a present");
        assert_eq!(a.state, WindowState::Normal);
        assert!(!a.focused);

        // Exactly one focused window, and it is the active workspace's.
        let focused: Vec<&WindowRow> = rows.iter().filter(|r| r.focused).collect();
        assert_eq!(focused.len(), 1);
        assert_eq!(focused[0].id, ids.lookup(&tid("b")).unwrap());
    }

    /// C1b: the shell-facing title tracks the window's own title, and falls
    /// back to the application identity for a window that has never set one.
    /// Pinned because a dock and a titlebar disagreeing about what a window is
    /// called is a bug that only shows up once both exist.
    #[test]
    fn snapshot_title_follows_the_window_title_then_falls_back_to_app_id() {
        let mut set = WorkspaceSet::new(1);
        set.insert(tid("a"), root());
        set.insert(tid("b"), root());

        const URL: &str = "fuchsia-pkg://camelliadesktop.org/camellia_play#meta/camellia_play.cm";
        let mut meta = HashMap::new();
        meta.insert(
            tid("a"),
            WindowMeta {
                app_id: app_id_from_url(URL),
                attention: false,
                title: Some("Big Buck Bunny".to_string()),
            },
        );
        meta.insert(tid("b"), meta_with(URL));

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &meta);
        let a = rows.iter().find(|r| r.id == ids.lookup(&tid("a")).unwrap()).unwrap();
        let b = rows.iter().find(|r| r.id == ids.lookup(&tid("b")).unwrap()).unwrap();

        assert_eq!(a.title, "Big Buck Bunny");
        // `app_id` is identity and must NOT follow the title -- a shell groups
        // and launches by it.
        assert_eq!(a.app_id, "camellia_play");
        assert_eq!(b.title, "camellia_play", "an untitled window reports its identity");
    }

    #[test]
    fn focus_on_an_inactive_workspace_is_not_reported_as_focused() {
        // Workspace 1 remembers a focused window, but nothing on it holds
        // real keyboard focus while workspace 0 is active.
        let mut set = WorkspaceSet::new(2);
        set.switch_to(1);
        set.insert(tid("c"), root());
        set.focus(tid("c"));
        set.switch_to(0);
        set.insert(tid("a"), root());

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &HashMap::new());
        let c = rows.iter().find(|r| r.workspace == 1).unwrap();
        assert!(!c.focused);
        assert_eq!(rows.iter().filter(|r| r.focused).count(), 1);
    }

    #[test]
    fn minimized_windows_are_listed_after_mapped_ones_deterministically() {
        let mut set = WorkspaceSet::new(1);
        for name in ["w1", "w2", "w3", "w4"] {
            set.insert(tid(name), root());
        }
        let work = root();
        set.minimize(&tid("w3"), work, root());
        set.minimize(&tid("w1"), work, root());

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &HashMap::new());
        assert_eq!(rows.len(), 4);
        let minimized: Vec<&str> = rows
            .iter()
            .filter(|r| r.state == WindowState::Minimized)
            .map(|r| r.app_id.as_str())
            .collect();
        // Minimized windows trail the mapped ones, in tile-id order.
        assert_eq!(minimized, vec!["w1", "w3"]);
        assert_eq!(rows[2].state, WindowState::Minimized);
        assert_eq!(rows[3].state, WindowState::Minimized);

        // Stable across rebuilds: a re-derived snapshot must compare equal, or
        // every parked watcher would wake on hash iteration order alone.
        let again = build_windows(&set, &mut ids, &HashMap::new());
        assert_eq!(rows, again);
    }

    #[test]
    fn snapshot_is_capped_and_keeps_the_topmost_windows() {
        let mut set = WorkspaceSet::new(2);
        // Workspace 1 (inactive) is overfull; workspace 0 (active) has one.
        set.switch_to(1);
        for i in 0..MAX_WINDOWS + 5 {
            set.insert(tid(&format!("w{i:04}")), root());
        }
        set.switch_to(0);
        set.insert(tid("active"), root());

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &HashMap::new());
        assert_eq!(rows.len(), MAX_WINDOWS);
        // The active workspace's window survives truncation: it sorts last.
        assert_eq!(rows.last().unwrap().app_id, "active");
        assert_eq!(rows.last().unwrap().workspace, 0);
    }

    #[test]
    fn attention_comes_from_metadata() {
        let mut set = WorkspaceSet::new(1);
        set.insert(tid("a"), root());
        let mut meta = HashMap::new();
        meta.insert(tid("a"), WindowMeta { app_id: None, attention: true, title: None });

        let mut ids = WindowIdRegistry::new();
        let rows = build_windows(&set, &mut ids, &meta);
        assert!(rows[0].attention);
    }

    #[test]
    fn workspaces_snapshot_counts_occupancy_including_minimized() {
        let mut set = WorkspaceSet::new(3);
        set.insert(tid("a"), root());
        set.insert(tid("b"), root());
        let work = root();
        set.minimize(&tid("b"), work, root());
        set.switch_to(2);
        set.insert(tid("c"), root());

        let row = build_workspaces(&set);
        assert_eq!(row.count, 3);
        assert_eq!(row.active, 2);
        assert_eq!(row.occupancy, vec![2, 0, 1]);
    }

    #[test]
    fn snapshot_changes_exactly_when_visible_state_changes() {
        let mut set = WorkspaceSet::new(2);
        set.insert(tid("a"), root());
        set.insert(tid("b"), root());
        let mut ids = WindowIdRegistry::new();
        let meta = HashMap::new();

        let base = build_windows(&set, &mut ids, &meta);
        // A pure re-derivation is equal (no spurious wakeups).
        assert_eq!(base, build_windows(&set, &mut ids, &meta));

        // Focus is visible state.
        set.focus(tid("a"));
        let focused = build_windows(&set, &mut ids, &meta);
        assert_ne!(base, focused);

        // So is a state change.
        let work = root();
        set.toggle_maximize(&tid("a"), work, root());
        assert_ne!(focused, build_windows(&set, &mut ids, &meta));

        // And so is a workspace switch, via the `focused` and ordering rules.
        let before_switch = build_windows(&set, &mut ids, &meta);
        set.switch_to(1);
        assert_ne!(before_switch, build_windows(&set, &mut ids, &meta));
    }

    fn fp(set: &WorkspaceSet, meta: &HashMap<TileId, WindowMeta>) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        fingerprint(set, |t| meta.get(t).map(WindowMeta::as_ref).unwrap_or_default(), &mut h);
        h.finish()
    }

    /// A18: the fingerprint moves whenever either snapshot moves, and stays
    /// put when neither does -- the property that makes skipping safe.
    #[test]
    fn the_fingerprint_moves_exactly_with_the_snapshots() {
        let mut set = WorkspaceSet::new(2);
        let mut meta = HashMap::new();
        let mut ids = WindowIdRegistry::new();
        let mut last =
            (build_windows(&set, &mut ids, &meta), build_workspaces(&set), fp(&set, &meta));
        let mut check = |set: &WorkspaceSet, meta: &HashMap<TileId, WindowMeta>, what: &str| {
            let now = (build_windows(set, &mut ids, meta), build_workspaces(set), fp(set, meta));
            let snap_changed = now.0 != last.0 || now.1 != last.1;
            assert_eq!(snap_changed, now.2 != last.2, "{what}: snapshot and fingerprint disagree");
            last = now;
        };
        let work = root();

        check(&set, &meta, "nothing");
        set.insert(tid("a"), root());
        check(&set, &meta, "open a");
        set.insert(tid("b"), root());
        check(&set, &meta, "open b");
        check(&set, &meta, "nothing again");
        set.focus(tid("a"));
        check(&set, &meta, "focus");
        set.toggle_maximize(&tid("a"), work, root());
        check(&set, &meta, "maximize");
        set.minimize(&tid("b"), work, root());
        check(&set, &meta, "minimize");
        meta.insert(tid("a"), WindowMeta { title: Some("Notes".into()), ..Default::default() });
        check(&set, &meta, "retitle");
        meta.insert(
            tid("a"),
            WindowMeta { title: Some("Notes".into()), attention: true, ..Default::default() },
        );
        check(&set, &meta, "attention");
        meta.insert(
            tid("a"),
            WindowMeta {
                title: Some("Notes".into()),
                attention: true,
                app_id: Some("org.camelliadesktop.X".into()),
            },
        );
        check(&set, &meta, "app id");
        set.switch_to(1);
        check(&set, &meta, "switch workspace");
        set.insert(tid("c"), root());
        check(&set, &meta, "open on the other workspace");
    }

    /// A window's rect is not in the snapshot, so moving it must not cost a
    /// build: this is the drag the acceptance is about.
    #[test]
    fn moving_a_window_does_not_move_the_fingerprint() {
        let mut set = WorkspaceSet::new(1);
        set.insert(tid("a"), root());
        let meta = HashMap::new();
        let before = fp(&set, &meta);
        set.set_floating_rect(&tid("a"), Rect { x: 40, y: 40, w: 300, h: 200 });
        assert_eq!(before, fp(&set, &meta));
    }
}
